//! WHIQ (item 70): tracked changes of a `.doc` ([MS-DOC]): text, paragraph marks and table rows inserted or deleted with Track
//! Changes on, with their authors and dates, read into the same model as `.docx` (`CharProps::ins` / `del`, `Paragraph::mark`,
//! `RowProps::ins` / `del`, `Document::revisions`). Before, a `.doc` opened with the deleted text as ordinary text.
//!
//! A character's revision marks are sprms of its CHPX ([MS-DOC] §2.6.1): `sprmCFRMarkIns` / `sprmCFRMarkDel` say it is
//! inserted / deleted; `sprmCIbstRMark` / `sprmCDttmRMark` give the insertion's author (an index into `SttbfRMark`) and date
//! (a DTTM); Word 2000 and later give the deletion's own in `sprmCIbstRMarkDel` / `sprmCDttmRMarkDel`, older files only the
//! first pair, which then holds for both. A paragraph mark (0x0D), a cell mark and a row-end mark (0x07) carry theirs the same
//! way, in the mark's CHPX.

use std::cell::RefCell;

use wordcraft_doc::{Revision, RevisionKind};

use crate::sprm::{self, Prl};

/// `sprmCFRMarkDel`: the character is a tracked deletion (Bool8).
const C_FRMARK_DEL: u16 = 0x0800;
/// `sprmCFRMarkIns`: the character is a tracked insertion (Bool8).
const C_FRMARK_INS: u16 = 0x0801;
/// `sprmCIbstRMark`: the insertion's author, an index into `SttbfRMark` (Word 97 files: the deletion's too).
const C_IBST_RMARK: u16 = 0x4804;
/// `sprmCDttmRMark`: the insertion's date, a DTTM (Word 97 files: the deletion's too).
const C_DTTM_RMARK: u16 = 0x6805;
/// `sprmCIbstRMarkDel`: the deletion's author (Word 2000 and later).
const C_IBST_RMARK_DEL: u16 = 0x4863;
/// `sprmCDttmRMarkDel`: the deletion's date (Word 2000 and later).
const C_DTTM_RMARK_DEL: u16 = 0x6864;

/// A character's marks: whether it is inserted / deleted, and who and when for each. The deletion's own author and date are
/// kept apart from the insertion's and chosen only when asked for, so the order of the sprms in the grpprl does not matter.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Marks {
    ins: bool,
    del: bool,
    ins_by: (u16, u32),
    del_ibst: Option<u16>,
    del_dttm: Option<u32>,
}

impl Marks {
    /// The marks a grpprl sets, applied over `self` in order (a piece's Prm after the CHPX).
    pub(crate) fn apply(&mut self, grpprl: &[u8]) {
        for prl in sprm::iter(grpprl) {
            self.apply_prl(&prl);
        }
    }

    pub(crate) fn apply_prl(&mut self, prl: &Prl) {
        // A ToggleOperand ([MS-DOC] §2.9.322): 0x01 on; 0x81 "opposite of the style's", which never carries a revision mark, so on
        // (Word writes it so); 0x00 and 0x80 ("as the style's") off.
        let b8 = || prl.operand.first().is_some_and(|b| *b == 0x01 || *b == 0x81);
        let u16_ = || match prl.operand {
            [a, b, ..] => u16::from_le_bytes([*a, *b]),
            _ => 0,
        };
        let u32_ = || match prl.operand {
            [a, b, c, d, ..] => u32::from_le_bytes([*a, *b, *c, *d]),
            _ => 0,
        };
        match prl.op {
            C_FRMARK_INS => self.ins = b8(),
            C_FRMARK_DEL => self.del = b8(),
            C_IBST_RMARK => self.ins_by.0 = u16_(),
            C_DTTM_RMARK => self.ins_by.1 = u32_(),
            C_IBST_RMARK_DEL => self.del_ibst = Some(u16_()),
            C_DTTM_RMARK_DEL => self.del_dttm = Some(u32_()),
            _ => {}
        }
    }

    /// The deletion's author and date: its own where the file gives them, else (a Word 97 file) the pair both share.
    fn deletion_by(&self) -> (u16, u32) {
        (self.del_ibst.unwrap_or(self.ins_by.0), self.del_dttm.unwrap_or(self.ins_by.1))
    }
}

/// The document's revisions as the walk finds them: one per run of neighbouring characters inserted (or deleted) by the same
/// author at the same time, as Word writes one `w:ins` / `w:del` per such run in a `.docx`.
///
/// Each revision holds its author's name, so its characters are charged to the walk's text budget like the text's own: a file
/// whose revisions all name one very long author otherwise multiplies that name without bound, and is refused with the
/// budget's reason instead.
pub(crate) struct Revisions<'a> {
    authors: Vec<String>,
    budget: &'a std::cell::Cell<u64>,
    list: RefCell<Vec<Revision>>,
    /// The revision the last character walked was inserted / deleted in, with its author and date: a neighbour with the same
    /// continues it.
    open: RefCell<[Option<((u16, u32), u32)>; 2]>,
}

impl<'a> Revisions<'a> {
    pub(crate) fn new(authors: Vec<String>, budget: &'a std::cell::Cell<u64>) -> Revisions<'a> {
        Revisions { authors, budget, list: RefCell::new(Vec::new()), open: RefCell::new([None, None]) }
    }

    /// A new story starts: nothing continues across stories.
    pub(crate) fn restart(&self) {
        *self.open.borrow_mut() = [None, None];
    }

    /// The revision ids (insertion, deletion) of the character walked now, whose marks are `m`; `None` when not marked.
    pub(crate) fn of(&self, m: &Marks) -> (Option<u32>, Option<u32>) {
        let ins = self.id(0, m.ins.then_some(m.ins_by), RevisionKind::Insert);
        let del = self.id(1, m.del.then(|| m.deletion_by()), RevisionKind::Delete);
        (ins, del)
    }

    fn id(&self, slot: usize, by: Option<(u16, u32)>, kind: RevisionKind) -> Option<u32> {
        let mut open = self.open.borrow_mut();
        let Some(by) = by else {
            open[slot] = None;
            return None;
        };
        if let Some((k, id)) = open[slot]
            && k == by
        {
            return Some(id);
        }
        let mut list = self.list.borrow_mut();
        let id = u32::try_from(list.len()).ok()?;
        // An index outside the table is [MS-DOC]'s default, 0: "Unknown" (the table's first entry); no table, no name
        let author = self.authors.get(by.0 as usize).or(self.authors.first()).cloned().unwrap_or_default();
        if !charge(self.budget, &author) {
            return None;
        }
        list.push(Revision::new(kind, author, dttm(by.1)));
        open[slot] = Some((by, id));
        Some(id)
    }

    pub(crate) fn into_list(self) -> Vec<Revision> {
        self.list.into_inner()
    }
}

/// Charge a revision's author name to the walk's text budget; false (and the budget spent, so the walk stops and the file is
/// refused with the budget's reason) when it does not fit.
fn charge(budget: &std::cell::Cell<u64>, author: &str) -> bool {
    let cost = author.chars().count() as u64;
    match budget.get().checked_sub(cost) {
        Some(left) => {
            budget.set(left);
            true
        }
        None => {
            budget.set(0);
            false
        }
    }
}

/// A DTTM ([MS-DOC] §2.9.75) as the date a `.docx` revision carries (`2026-12-11T09:30:00Z`); empty for 0 (no date) and for a
/// date that does not exist (a 31 February, a month 13): a `.docx` holds only a real date (xsd:dateTime), so such a change is
/// one with no date, as a `.docx` change without `w:date` is.
fn dttm(v: u32) -> String {
    if v == 0 {
        return String::new();
    }
    let minute = v & 0x3F;
    let hour = (v >> 6) & 0x1F;
    let day = (v >> 11) & 0x1F;
    let month = (v >> 16) & 0x0F;
    let year = 1900 + ((v >> 20) & 0x1FF);
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return String::new(),
    };
    if !(1..=days).contains(&day) || hour > 23 || minute > 59 {
        return String::new();
    }
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:00Z")
}

/// The authors of the tracked changes: `SttbfRMark` ([MS-DOC] §2.9.290), an extended STTB of the names.
pub(crate) fn authors(table: &[u8], fc: u32, lcb: u32) -> Vec<String> {
    let Some(b) = table.get(fc as usize..(fc as usize).saturating_add(lcb as usize)) else { return Vec::new() };
    if b.len() < 6 || b[0..2] != [0xFF, 0xFF] {
        return Vec::new();
    }
    let count = u16::from_le_bytes([b[2], b[3]]) as usize;
    let extra = u16::from_le_bytes([b[4], b[5]]) as usize;
    let mut at = 6usize;
    let mut out = Vec::new();
    for _ in 0..count {
        let Some(cch) = b.get(at..at + 2).map(|x| u16::from_le_bytes([x[0], x[1]]) as usize) else { break };
        at += 2;
        let Some(chars) = b.get(at..at + cch * 2) else { break };
        at += cch * 2 + extra;
        // UTF-16: a character outside the BMP is two units
        let units: Vec<u16> = chars.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        out.push(String::from_utf16_lossy(&units));
    }
    out
}

/// WHIQ (item 70): a row inserted or deleted with Track Changes is a change of its own — a revision of its own, as a `.docx` row's
/// `w:ins` / `w:del` is (the walk runs a revision on from the paragraph mark before a table into its rows, so resolving one
/// resolved the other) — and the cell marks and text in it inserted / deleted by the same author at the same time are part of it
/// (the walk gives a cell mark after unmarked text a revision of its own, so accepting the row left them marked).
///
/// A row's own revision copies the author's name too, so it is charged to the text budget as the walk's are.
pub(crate) fn unify_rows(blocks: &mut [std::sync::Arc<wordcraft_doc::Block>], revs: &mut Vec<Revision>, budget: &std::cell::Cell<u64>) {
    use wordcraft_doc::Block;
    let same = |revs: &[Revision], a: Option<u32>, row: Option<u32>| match (a, row) {
        (Some(a), Some(r)) => {
            let (x, y) = (revs.get(a as usize), revs.get(r as usize));
            x.zip(y).is_some_and(|(x, y)| x.kind == y.kind && x.author == y.author && x.date == y.date)
        }
        _ => false,
    };
    let fresh = |revs: &mut Vec<Revision>, r: Option<u32>| -> Option<u32> {
        let copy = revs.get(r? as usize)?.clone();
        if !charge(budget, &copy.author) {
            return None;
        }
        let id = u32::try_from(revs.len()).ok()?;
        revs.push(copy);
        Some(id)
    };
    for b in blocks.iter_mut() {
        let Block::Table(t) = std::sync::Arc::make_mut(b) else { continue };
        for row in &mut t.rows {
            let (old_i, old_d) = (row.props.ins, row.props.del);
            let (ri, rd) = (fresh(revs, old_i), fresh(revs, old_d));
            (row.props.ins, row.props.del) = (ri, rd);
            for cell in &mut row.cells {
                for cb in cell.blocks.iter_mut() {
                    if let Block::Para(p) = std::sync::Arc::make_mut(cb) {
                        for run in p.runs.iter_mut().map(|r| &mut r.props).chain(std::iter::once(&mut p.mark)) {
                            if same(revs, run.ins, ri) {
                                run.ins = ri;
                            }
                            if same(revs, run.del, rd) {
                                run.del = rd;
                            }
                        }
                    }
                }
                unify_rows(&mut cell.blocks, revs, budget);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dttm_is_a_date() {
        // 2026-12-11 09:30: minutes 30, hours 9, day 11, month 12, year 126
        let v = 30 | (9 << 6) | (11 << 11) | (12 << 16) | (126 << 20) | (4 << 29);
        assert_eq!(dttm(v), "2026-12-11T09:30:00Z");
        assert_eq!(dttm(0), "");
        let date = |y: u32, m: u32, d: u32| dttm((d << 11) | (m << 16) | ((y - 1900) << 20));
        assert_eq!(date(2026, 2, 31), "", "no 31 February");
        assert_eq!(date(2026, 4, 31), "", "no 31 April");
        assert_eq!(date(2026, 13, 1), "", "no month 13");
        assert_eq!(date(2023, 2, 29), "", "2023 is not a leap year");
        assert_eq!(date(2024, 2, 29), "2024-02-29T00:00:00Z");
        assert_eq!(date(1900, 2, 29), "", "1900 is not a leap year");
        assert_eq!(date(2000, 2, 29), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn the_deletions_own_author_holds_whatever_the_order() {
        let ops = |order: &[(u16, &[u8])]| {
            let mut m = Marks::default();
            for (op, operand) in order {
                m.apply_prl(&Prl { op: *op, operand });
            }
            m.deletion_by()
        };
        let ibst_del: (u16, &[u8]) = (C_IBST_RMARK_DEL, &[2, 0]);
        let dttm: (u16, &[u8]) = (C_DTTM_RMARK, &[7, 0, 0, 0]);
        let ibst: (u16, &[u8]) = (C_IBST_RMARK, &[1, 0]);
        assert_eq!(ops(&[ibst_del, dttm, ibst]), (2, 7));
        assert_eq!(ops(&[ibst, dttm, ibst_del]), (2, 7));
        assert_eq!(ops(&[ibst, dttm]), (1, 7), "a Word 97 file: one pair for both");
    }

    #[test]
    fn an_author_outside_the_bmp_is_read_whole() {
        let name = "Ann \u{1F600} \u{20000}";
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut b = vec![0xFF, 0xFF, 1, 0, 0, 0];
        b.extend_from_slice(&(units.len() as u16).to_le_bytes());
        for u in units {
            b.extend_from_slice(&u.to_le_bytes());
        }
        let lcb = b.len() as u32;
        assert_eq!(authors(&b, 0, lcb), [name]);
    }

    #[test]
    fn a_long_author_is_charged_to_the_text_budget() {
        let budget = std::cell::Cell::new(25);
        let r = Revisions::new(vec!["Unknown".into(), "A".repeat(10)], &budget);
        let m = |ins: bool| Marks { ins, ins_by: (1, 7), ..Marks::default() };
        assert!(r.of(&m(true)).0.is_some());
        let _ = r.of(&m(false));
        assert!(r.of(&m(true)).0.is_some());
        assert_eq!(budget.get(), 5);
        let _ = r.of(&m(false));
        assert_eq!(r.of(&m(true)).0, None, "the third does not fit");
        assert_eq!(budget.get(), 0, "spent: the walk stops and the file is refused");
    }

    #[test]
    fn neighbours_by_the_same_author_and_time_are_one_revision() {
        let budget = std::cell::Cell::new(u64::MAX);
        let r = Revisions::new(vec!["Unknown".into(), "Ann".into()], &budget);
        let m = |ins: bool, del: bool, a: u16| Marks { ins, del, ins_by: (a, 7), ..Marks::default() };
        let (a, _) = r.of(&m(true, false, 1));
        let (b, _) = r.of(&m(true, false, 1));
        assert_eq!(a, b);
        let _ = r.of(&m(false, false, 1));
        let (c, _) = r.of(&m(true, false, 1));
        assert_ne!(a, c, "a gap starts a new revision");
        let (d, _) = r.of(&m(true, false, 0));
        assert_ne!(c, d, "another author starts a new revision");
        let (_, e) = r.of(&m(false, true, 1));
        assert!(e.is_some());
        let list = r.into_list();
        assert_eq!(list.len(), 4);
        assert_eq!((list[0].author.as_str(), list[0].kind), ("Ann", RevisionKind::Insert));
        assert_eq!(list[3].kind, RevisionKind::Delete);
    }
}
