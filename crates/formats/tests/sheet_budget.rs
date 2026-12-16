//! WHIQ (item 76): a spreadsheet data source (mail merge recipients) is bounded by the process's memory budget — what it inflates
//! and the cells it keeps — and refused in words past it, never cut. Its own test binary: the budget is process-wide.

use std::io::{Cursor, Write};

use wordcraft_formats::sheet::{Pick, read_rows};

fn zip(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, body) in entries {
        z.start_file(*name, o).unwrap();
        z.write_all(body.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

#[test]
fn a_data_source_past_the_memory_budget_is_refused_in_words() {
    wordcraft_doc::memory::set_budget(16 << 20);
    // huge repeat counts: refused in words once the cells pass the budget's half (they were cut at 2,000,000 without a word)
    let row = r#"<table:table-row table:number-rows-repeated="4000000000"><table:table-cell office:value-type="string" table:number-columns-repeated="4000000000"><text:p>x</text:p></table:table-cell></table:table-row>"#;
    let content = format!(
        r#"<office:document-content xmlns:office="o" xmlns:table="t" xmlns:text="x"><office:body><office:spreadsheet><table:table table:name="S">{row}</table:table></office:spreadsheet></office:body></office:document-content>"#
    );
    let book = zip(&[("mimetype", "application/vnd.oasis.opendocument.spreadsheet"), ("content.xml", &content)]);
    let e = read_rows(&book, Pick::Index(0)).unwrap_err();
    assert!(e.contains("memory budget of 16 MB") && e.contains("split the data source"), "{e}");
    // a zip bomb: a tiny entry that inflates past the budget is refused, naming it
    let big = "<a>".to_string() + &"x".repeat((16 << 20) + 10) + "</a>";
    let bomb = zip(&[("mimetype", "application/vnd.oasis.opendocument.spreadsheet"), ("content.xml", &big)]);
    assert!(bomb.len() < 1 << 20, "the bomb is small: {}", bomb.len());
    let e = read_rows(&bomb, Pick::Index(0)).unwrap_err();
    assert!(e.contains("memory budget of 16 MB"), "{e}");
    wordcraft_doc::memory::set_budget(0);
}
