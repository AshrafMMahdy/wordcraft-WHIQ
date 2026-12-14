# WHIQ changes to WordCraft

Branch `whiq` of the White Hat IQ fork of [storytold/wordcraft](https://github.com/storytold/wordcraft).
The platform runs `wordcraft-cli mcp` headless, one process per caller and document, behind a
supervisor, with the read/write roots set to the chat's folder and the author set to the caller.
The agents that call it run long and unattended, so the rule for every tool is **no dead stops**:
every limit is a recoverable answer, never a failure. This file lists every change, why, and how it
is tested. Upstream code is changed as little as possible (new modules carry the WHIQ work; touched
upstream lines are marked `WHIQ`), so upstream merges stay easy.

Build: `cargo build --release -p wordcraft-cli` (set `CRAFT_FONTS_DIR` to a checkout of
[storytold/craft-fonts](https://github.com/storytold/craft-fonts) at the pin the three craft forks
share, 43913056, so the Arabic fallback face is embedded: "Parity pass" below). The shared
contract surface, item by item for the three forks: `CONTRACT-PARITY.md`. Tests: `cargo test`; the contract suite alone:
`cargo test -p wordcraft-cli --test mcp_contract`; end-to-end smoke of a built binary:
`tests/mcp-contract/smoke.sh [path/to/wordcraft-cli]`.

## 1. The shared MCP contract (craft-fork-contract.md §1–10)

| # | Change | Where | Tested by (`tests/mcp-contract/contract.rs` unless noted) |
|---|---|---|---|
| 1 | Every tool error is `{code, reason, next_step}` plus details (`closest`, `retry_after_ms`, `recovered`, `job_id`…), in `structuredContent.error` and as the text. Engine messages are classified: `unknown_tool`, `unknown_command` (closest ids), `bad_params` (what the tool takes), `not_found` (closest file names in the folder, or closest phrases for `select_text`), `path_refused`, `out_of_range`, `not_available`, `needs_app`, `needs_password`, `busy`, `evicted`, `internal`, `too_large`, `job_not_found`, `failed`. JSON-RPC errors carry the same shape in `data`. | `crates/mcp/src/contract.rs`, `whiq.rs` | `errors_carry_code_reason_and_next_step`; every call in the suite is checked by `client::check_shape`; unit tests in `contract.rs` |
| 2 | Nothing hangs. `wordcraft-cli mcp` now serves through a runtime: a reader thread, a worker thread that owns the document, and a main thread that never waits on it. A call that needs the document while another runs answers `busy` with `retry_after_ms` (and the `job_id` when one runs). A call still running after `--job-after-ms` (default 15000) answers with a `job_id`; `background: true` makes any call a job at once; `job_status` reports `running` (elapsed and progress: round 2, part 4) or the tool's own result, which is kept (the newest 64 jobs) so it survives client timeouts. A cancelled request (`notifications/cancelled`, which clients also send on their own timeouts) becomes a job too; the `cancel` tool stops a call. `initialize`, `ping`, `tools/list`, `resources/list`, `server_status`, `job_status` and `cancel` are answered by the main thread at any time. | `crates/mcp/src/runtime.rs` | `a_long_call_becomes_a_job_and_others_get_busy` (uses the `__sleep` test hook) |
| 3 | Work is never lost. The open document is published after every call; it is auto-saved to `<name>.recovered-<stamp>.docx` inside the write root (else the document's folder) on SIGTERM / SIGINT / SIGHUP (and console close on Windows, via `ctrlc`), when the client disconnects with unsaved changes, on a panic outside a command (answered `internal` with the path), on `close_document` with unsaved changes, and when memory passes `--max-memory-mb` (the process's resident memory as the operating system counts it, on Linux, Windows and macOS: round 2, part 3; the document is closed after the call, the call's answer says so, and the next call answers `evicted`). A marker (`.wordcraft-recovered.json`) lets the next process on the same root answer `evicted` with the file and the step (`open_document` on it) on the first call that needs the document. The same state is never auto-saved twice. | `crates/mcp/src/recover.rs`, `runtime.rs`, `server.rs` | `sigterm_auto_saves_and_the_next_call_names_the_file`, `disconnecting_with_unsaved_work_auto_saves_it`, `a_panic_is_answered_and_the_work_auto_saved` (`__panic` hook), `memory_pressure_evicts_with_the_work_auto_saved` |
| 4 | (Item 26: replaced by the answer rule, below.) Oversized results are trimmed: the result's largest list (or text) is cut to `--max-result-bytes` (default 100000; per call `max_bytes`) with `truncated: true`, `continue_from`, `total` and a `next_step`; passing `continue_from` back continues. Images: `render_page` keeps the PNG total under 16 MB, continuing with `continue_from` across a page range, and answers `too_large` with the largest DPI that fits for a single page. `server_status` reports version, pid, uptime, memory (resident, document estimate, limit), the open document (name, path, unsaved changes, paragraphs, words), the running call, jobs, recovered files, roots, author and limits. | `contract.rs` (`trim`), `whiq.rs`, `runtime.rs` (`status_json`) | `oversized_results_are_trimmed_with_continue_from`; unit tests in `contract.rs` |
| 5 | Forgiving inputs: tool names, command ids (in `execute` and `batch`) and argument names match case-insensitively and in either spelling (`SaveDocument`, `save-document`, `FORMAT_BOLD`, `keep_going`), short aliases (`open`, `save`, `status`…) resolve, numbers and booleans given as strings are read as such, and arguments outside the schema are dropped with a warning on a successful call. `select_text` falls back to a case-insensitive match (with a warning) and answers `not_found` with the closest phrases. | `contract.rs` (`normalise_args`, `unique_match`), `whiq.rs` | `inputs_are_forgiving_with_warnings` |
| 6 | Paths: confinement as upstream (`--automation-read-root` / `--automation-write-root`, links followed); relative paths now resolve inside the write root (the server runs in it). Every save stays atomic (temp + fsync + rename) and never silently replaces a file: under MCP the file a save would replace is first kept as `OLD_<name>` (`OLD_2_<name>`… when taken; a hard link, or a copy where links don't exist), and the response lists it (`kept_previous`) with a warning; `overwrite: true` replaces. This is an engine-level policy (`file_access::with_overwrite`) applied in `safe_save` just before the rename, so it covers every command that writes (save, export, print to PDF, PNG, templates, mail merge…). | `crates/engine/src/file_access.rs`, `crates/engine/src/io/safe_save.rs`, `apps/wordcraft-cli/src/main.rs` | `saves_are_confined_atomic_and_never_silently_overwrite`; `safe_save::keep_old_keeps_the_replaced_file_beside_the_new_one` (engine) |
| 7 | Caller identity: `--author NAME` at start (upstream) and an optional `caller` argument on every tool: tracked changes, comments and the saved document's last-modified-by carry it for that call; the default comes back after. | `whiq.rs` (`call_tool`) | `tracked_changes_and_comments_carry_the_caller` |
| 8 | Annotations: `readOnlyHint` only on reads (`list_commands`, `get_text`, `inspect_document`, `render_page`, `parity`, `screenshot`, `ui_inspect`, `server_status`, `job_status`), `destructiveHint` on every tool that can delete or overwrite (editing tools, saves and exports, opening or starting a document, which replaces the open one), `idempotentHint` where true. Every result carries `structuredContent` (an object; other values under `result`). | `whiq.rs` (`tool_definitions`) | `annotations_say_what_each_tool_does` |
| 9 | `tests/mcp-contract/`: `contract.rs` drives the built binary over stdio (registered as the `mcp_contract` test of `wordcraft-cli`, so `cargo test` builds and runs it; `WORDCRAFT_CLI` tests another binary), `client/` is its MCP client, `smoke.sh` runs a built binary end to end. Test hooks `__sleep` and `__panic` exist only with `WORDCRAFT_MCP_TEST_HOOKS=1`. | `tests/mcp-contract/` | `cargo test -p wordcraft-cli --test mcp_contract`, `tests/mcp-contract/smoke.sh` |
| 10 | Bidi/Arabic: upstream already makes a paragraph right to left when its first letters are Arabic or Hebrew and nothing sets its direction, and shapes and joins Arabic in layout, PNG and PDF (fonts embedded as subsets). WHIQ: `type_text` with `paragraphs: true` gives each new line the direction of its first strong character (an English line after an Arabic one is left to right, rather than inheriting the previous paragraph's direction); release builds (`CRAFT_FONTS_REQUIRED`) now fail without an Arabic face in craft-fonts, so the Arabic fallback font is always in the binary. | `whiq.rs` (`type_text`), `crates/fonts/build.rs` | `arabic_paragraphs_are_right_to_left_and_exported_with_embedded_fonts` |

New tools: `server_status`, `job_status`, `export_pdf` (path, page range, markup), `close_document`
(auto-saves unsaved changes unless `discard: true`), and `render_page` gains `pages` (a range),
`dpi` and `markup`. New `wordcraft-cli mcp` flags: `--job-after-ms`, `--max-result-bytes`,
`--max-memory-mb`. New dependency: `ctrlc` 3.4 (MIT/Apache-2.0) in `wordcraft-mcp`.

Limits worth knowing: `OLD_` keeping, auto-save and memory eviction apply to the headless server
(`--connect` drives the desktop app, which has its own saving and recovery). On Windows a
supervisor that kills the process outright (TerminateProcess) can't be caught (Ctrl+C, Ctrl+Break
and closing the console are): checkpoints cover it (round 2, part 2).

## 2. Lossless round trip of a customer's document

Before: unknown elements in `word/document.xml`, headers, footers, notes and comments were
dropped on open (`_ => {}` in the readers), wrappers without a model (`w:customXml`,
`w:smartTag`, `w:bdo`, `w:dir`) were unwrapped, unmodelled run, paragraph and section properties
(`w14:ligatures`, `w:divId`, `w:cnfStyle`, `w:paperSrc`, `w:printerSettings`…) were lost, only one
branch of an `mc:AlternateContent` was kept (a shape lost its VML fallback, a 3-D model became its
picture), and parts referenced only from such markup were dropped with it.

| Change | Where | Tested by |
|---|---|---|
| Namespaces no reader knows are named by a hash of their URI (`?hhhhhhhh:`) instead of collapsing to `?:`, so their markup can be written back; `El::to_xml_ext` writes them with the prefix `xhhhhhhhh` declared on the element, and `mc:Choice/@Requires` likewise. The writer hoists those declarations to each part's root and lists the prefixes in its `mc:Ignorable` (Word skips what it doesn't know). | `crates/docx/src/xml.rs`, `write/passthrough.rs` (`hoist_namespaces`) | unit tests in `xml.rs`, `write/passthrough.rs` |
| Opaque pass-through nodes, in order (`InlineObject::Opaque` gains `refs`, its relationships): an unknown block-level element becomes a `docx-block` object written before the next paragraph (or after the story's last); unknown elements among runs and inside runs become `docx` objects; wrappers keep their start/end tags (`docx-open`/`docx-close`, `docx-block-open`/`docx-block-close`), written balanced (a tag whose partner was edited away is left out; wrappers never cross a content control or hyperlink). Parts their relationships reach are carried (`keep_part_tree`), with relationships renumbered on write. | `crates/docx/src/read/passthrough.rs`, `read/story.rs`, `write/passthrough.rs`, `write/story.rs`, `crates/doc/src/para.rs` | `crates/docx/tests/corpus_roundtrip.rs` |
| Unmodelled properties kept as markup: `CharProps::ext_xml` (run properties, also in styles), `ParaProps::ext_xml` (written last in `w:pPr`, where CT_PPrBase puts `w:divId`/`w:cnfStyle`), `SectionProps::ext` (with relationships: `w:printerSettings`), written at their schema positions (`w:paperSrc` after `w:pgMar`, `w:noEndnote` after `w:vAlign`, `w:rtlGutter` after `w:bidi`, the rest last). | `crates/doc/src/props.rs`, `section.rs`, `crates/docx/src/read/props.rs`, `write/props.rs`, `write/story.rs` | `corpus_roundtrip.rs`; `every_char_prop_round_trips`, `every_para_prop_round_trips` (`crates/docx/tests/roundtrip.rs`, extended) |
| `mc:AlternateContent` at run level: the object read from the chosen branch is fingerprinted; the whole `AlternateContent` (every branch, with its parts) is kept under that fingerprint, and an object still unchanged at save time (text box text included) is written back with every branch (fresh drawing ids, relationships renumbered). An edited object is written from the model. | `read/story.rs`, `read/passthrough.rs` (`keep_alternate`), `write/passthrough.rs` (`fingerprint`, `kept_alternate`) | `corpus_roundtrip.rs` (`w14-future-markup.docx`, `model-3d.docx`) |
| The round-trip diff tool: part lists (a part saved under another name with identical bytes counts as renamed), every part's relationships (by type and target), binary parts byte for byte, and the story parts as a namespace-expanded normalised tree (rsids, `w14:paraId`/`textId`, proofing marks and empty property containers left out): an element inventory (anything fewer after the save is a loss; a field counts the same as `w:fldSimple` or `w:fldChar`), the paragraph texts, and the first differing line. `wordcraft-cli roundtrip-check FILE [--save OUT]` runs it on any file (exit 1 when something is lost); the MCP tool `roundtrip_check` does too. | `crates/docx/src/roundtrip.rs`, `apps/wordcraft-cli/src/main.rs`, `crates/mcp/src/whiq.rs` | `corpus_roundtrip.rs` (`the_diff_tool_reports_dropped_parts_relationships_and_elements`), unit tests |
| The corpus: ten hand-written packages (from ECMA-376 and [MS-DOCX], no file produced by Word): tracked insertions/deletions/formatting/paragraph marks with a move and a comment; SmartArt (data, layout, quick style, colours, drawing); a chart with its workbook; custom XML (block, inline, data-bound content control, custom XML part); `w14` run effects and ligatures, a `w14` check box, a `wps` shape with its VML fallback, `w:bdo`/`w:dir`, proofing marks and markup in an ignorable future namespace (block, inline, in a run); an OLE object with its preview; a 3-D model with its picture fallback; header/footer with fields and future markup, footnotes with `w14` run properties; a macro project (`.docm`); `w:altChunk` with its part, `w:divId`, `w:cnfStyle`, custom XML in a table cell, `w:paperSrc`/`w:rtlGutter`/`w:printerSettings`. Open + save of each keeps every part and relationship and drops no element, saving twice is stable, and through MCP (open_document, save_document, and after an edit elsewhere) the same holds. Written to `target/whiq-corpus/` (`$WHIQ_CORPUS_DIR`) with the saved copies, to open in Word. | `crates/docx/tests/corpus/mod.rs` | `corpus_roundtrip.rs`; `every_corpus_document_survives_open_and_save_through_mcp` (contract suite) |

Behaviour changes upstream tests pinned (updated, marked WHIQ): the smart tag's and custom XML's
tags now precede a content control's start marker (`fixtures.rs::hyperlink_runs_and_wrappers`);
an unknown element that refers to a part keeps the part (`passthrough.rs::parts_the_writer_owns_or_the_body_refers_to_are_not_carried`).

Round 2 (below, "Lossless, fully") keeps what this part still dropped: block-level
`mc:AlternateContent` keeps both branches, `w:customXml` around tables, rows and cells, unknown
attributes on modelled elements. Objects inside an unknown element are still not editable (they
ride along as markup).

## 3. Review tooling (parity with the platform's edit_docx)

| Change | Where | Tested by |
|---|---|---|
| Engine command `review.edit`: a batch of operations located by anchor text — `replace` (one occurrence, the n-th, or `all`), `insert` (text before/after the anchor), `insert_paragraph` (before/after the anchor's paragraph, optional style; `\n` makes several), `delete_paragraph`, `delete`, `comment` — applied as tracked changes by the session's author dated now, touching nothing else. Anchors match exactly, else ignoring case, else ignoring typographic quotes/dashes/spaces, else fuzzily (words-aligned windows, score ≥ `minScore`, default 0.8); each result reports the match kind, score, text found and paragraph, the location, and the ids of the changes it made. Each operation gets revisions of its own (the engine otherwise reuses one revision per author and second), so its changes can be accepted apart from the others. All or nothing: a failed operation restores the document (the session's snapshot) and the error names it with the closest phrases; `keepGoing` applies the rest. Operation names and keys are forgiving (`insertParagraph`, `find`/`anchor`, `with`/`replace`/`text`). | `crates/engine/src/cmd/whiq_review.rs` (`review.edit`, `review.find`); visibility of `review::{Change, changes, resolve_sel}` opened to the crate | engine unit tests in `whiq_review.rs`; `hostile_params_never_panic` covers the new commands |
| `review.changeReport`: every tracked change with a content-addressed id (kind, author, date, text, n-th such change: stable while other changes are accepted or rejected), kind, author, date, text, paragraph, location and context, the comments, the authors and counts; filter by author or kind. `review.resolve`: accept or reject by ids, author, kind or all — the changes chosen from one reading of the list, each resolved on its own text, mark, row or formatting by its revision, in one pass, from the runs as they were (a move's other end goes with it; an id asked for and not resolved is in `notFound`; a `note` says when ids of identical changes were renumbered; item 70). | `whiq_review.rs` | engine unit tests |
| MCP tools `review_edit`, `list_changes`, `accept_changes`, `reject_changes`, `find_anchor`, and `compare_documents` (the engine's compare exposed with the change report as its structured result). `caller` signs the changes. | `crates/mcp/src/whiq_review.rs`, `whiq.rs` | `review_edits_by_anchor_are_tracked_reported_and_resolvable` (contract suite), `smoke.sh` |

## 4. Markdown import of the platform's document shapes, and themes

| Change | Where | Tested by |
|---|---|---|
| (Removed in item 63.3, 2026-12-09: engine command `file.importMarkdown` / MCP `import_markdown`, a new document from Markdown with the platform's shapes. A report is written the Word way; `open` reads a `.md` natively. See the last section.) | | |
| Themes as one style batch: engine command `styles.applyTheme` on any document (since item 63.3 in `whiq_theme.rs`): body and heading fonts (and size), text colour, heading colours (primary; Subtitle, Heading 3–4 in the accent), link colour, table header fill and text, a logo top right in the header. Forgiving keys (`fonts.body` or `font`, `colors.primary` or `primary_color`, `#` optional). | `whiq_markdown.rs` (`Theme`, `apply_theme`) | same tests |
| `render_page` without `markup` now renders the printed page (no spelling marks or editing view furniture); `markup: true` gives Print Markup. | `crates/mcp/src/whiq.rs` | contract suite |
| (W1, `toc: true` of `import_markdown`, went with it in item 63.3.) | | |

## 5. Render: PNG at a DPI and PDF, with and without markup, for a page range

| Change | Where | Tested by |
|---|---|---|
| MCP `render_page`: `page` or a range (`pages: "1-3,5"`, `"4-"`), `dpi` (7–576, default 96; or `scale` px/pt), `markup` (true: Print Markup with tracked changes marked up and comment balloons; false, the default: the printed page). One image per page plus a summary (`pages`, sizes, `total_pages`); a range over 16 MB of PNG continues with `continue_from`; a single page too big answers `too_large` with the largest DPI that fits; pages outside the document answer `out_of_range`. MCP `export_pdf`: `pages` range and `markup` (the engine's print-to-PDF), fonts embedded as subsets. Headless rendering takes `markup` (printed layout) or, without it, the editing layout as before. | `crates/mcp/src/whiq.rs`, `crates/mcp/src/lib.rs` | `pages_render_to_png_and_pdf_by_range_with_and_without_markup` (contract suite: PNG sizes by DPI, ranges, markup changes the image and the PDF, PDF page counts, errors) |
| Command line: `wordcraft-cli render FILE OUT.png --pages 2-4 [--dpi D] [--markup]` writes `OUT-2.png`…; `wordcraft-cli convert IN OUT.pdf --pages 2-4 [--markup]`. | `apps/wordcraft-cli/src/main.rs` | same test |
| Comparing two documents over MCP: `compare_documents` (part 3). | | |

## Round 2, 1. Lossless, fully: alternate content, custom XML around tables, unknown attributes

| Change | Where | Tested by |
|---|---|---|
| A block-level `mc:AlternateContent` keeps **both** branches. The branch the reader understands (a `Choice` whose requirements it knows, else the `Fallback`) is read and shown; markers (`docx-alt-open` / `docx-alt-close`) around its blocks hold the whole element with that branch's content replaced by a slot, and a fingerprint of the blocks. Saving writes the element back with the shown branch written from the model, the other branches as they were (relationships renumbered), while the blocks are unchanged; edited, the blocks are written alone (the other branch would show the old text). A branch with nothing the model reads keeps the whole element as unknown block markup. Markup waiting before the element (an unknown block element, a bookmark) stays before it. | `crates/docx/src/read/story.rs` (`read_block_alternate`, `wrap_blocks`, `put_before`), `write/passthrough.rs` (`decide_alternates`, `blocks_fingerprint`, `open_marker` / `close_marker`), `write/story.rs` (`blocks`) | `corpus_roundtrip.rs`: `block-alternate-content.docx` (a `fut2` choice with an unknown element, paragraphs and a table, and a `w14` choice table), `kept_markup_gives_way_to_edits` |
| `w:customXml` around a table, around paragraphs and a table, nested around a table, around a row and around a cell: kept in place. Tables, rows and cells gain `wraps` (`OpaqueWrap`: kept start and end tags, and how many content controls each encloses, so wrappers and controls nest as they did); splitting a table moves the ends to its second part. | `crates/doc/src/table.rs` (`OpaqueWrap`, `WrapTag`), `read/story.rs` (`collect`, `wrap_blocks`), `write/story.rs` (`table`), `write/passthrough.rs` (`open_around`, `close_around`), `crates/engine/src/cmd/table.rs` (split) | `custom-xml-tables.docx` |
| Attributes the model has no field for, on elements it reads: kept and written back. The reader asks the writer what it would write for the properties it read (a run's `w:rPr`, a paragraph's `w:pPr`, `w:tblPr`, `w:trPr`/`w:tblPrEx`, `w:tcPr`, `w:sectPr`) and keeps, per element path, the attributes it leaves out or writes another way with what it does write (the signature); on save an element written exactly as its signature (unedited) gets the file's attributes back: theme colours and fonts (`w:themeColor`, `w:themeShade`, `w:asciiTheme`…), `w:lang w:eastAsia`, `w:rFonts w:hint`, `w:pgSz w:code`, `w14:shadow w14:algn`, attributes in unknown namespaces. An edited element is written from the model alone, so a kept attribute never contradicts an edit (no stale `w:themeColor` on a recoloured run). The elements holding them keep theirs too: `w:p`, `w:r`, `w:hyperlink` (`w:tooltip`…), `w:tbl`, `w:tr`, `w:tc`, `w:sectPr`. Revisions keep `w16du:dateUtc` (per author and date) on `w:ins`, `w:del`, `w:moveFrom`/`To`, `w:rPrChange`, `w:pPrChange` and the rest. The main part's root keeps `mc:PreserveAttributes` / `PreserveElements` / `ProcessContent`. | `crates/docx/src/keep.rs` (new), `read/props.rs`, `read/story.rs`, `read/mod.rs`, `write/props.rs`, `write/story.rs`, `write/mod.rs`; `ext_attrs` on `CharProps`, `ParaProps`, `TableProps`, `RowProps`, `CellProps`, `SectionProps` | `unknown-attributes.docx`, `kept_markup_gives_way_to_edits`, unit tests in `keep.rs` |
| Unknown table, row and cell properties (`w:cnfStyle`, `w:tblCellSpacing`, a row's `w:jc`…): kept as markup (`ext_xml` on `TableProps`, `RowProps`, `CellProps`), written where CT_TblPr / CT_TcPr put them. | `read/passthrough.rs` (`table_ext`), `write/props.rs`, `keep.rs` (`insert_ordered`) | real Word files (below) |
| Drawings: the original `w:drawing` (its text boxes' content left out) is kept under the object's fingerprint; saving the object unchanged gives the written drawing the attributes and elements of the original the writer leaves out (`wp14:anchorId`, `wp14:editId`, `a:graphicFrameLocks`, extension lists, a picture's hyperlink with its relationship), never beside something the writer says another way. A drawing with alternate content inside it (a picture with a fallback picture) is kept whole and written back while unchanged. A drawing or OLE object the reader can't show, and a VML horizontal rule, are kept as markup. | `read/passthrough.rs` (`keep_drawing`), `write/passthrough.rs` (`merge_kept_drawing`, `merge_kept`), `read/story.rs` | `unknown-attributes.docx`, real Word files |
| The diff tool: attributes are compared too (an inventory of `element@attribute`); run properties are compared per character (a save may merge runs that look the same; an rgb beside a theme colour is its cache); headers and footers are paired by the section and slot using them (a save may number them differently); a field's attributes count the same however the field is written. | `crates/docx/src/roundtrip.rs` | `corpus_roundtrip.rs` |

**Real Word files.** The repository must not carry files produced by Word (AGENTS.md), so
`real_word_files_keep_what_the_fork_keeps` (`crates/docx/tests/corpus_roundtrip.rs`) runs on every
`.docx`/`.docm` in `$WHIQ_REAL_DOCX_DIR` when it is set: open + save must lose nothing in the
classes this fork keeps (markup and attributes in extension or unknown namespaces, alternate
content, custom XML), and every other difference is printed. Run here on the 114 Word-produced test
documents of Apache POI (`test-data/document`, Apache-2.0, fetched into the scratchpad, not
committed): it passes. No real Word file has a block-level `mc:AlternateContent` or `w:customXml`
(Word has not written custom XML markup since 2010, and writes alternate content inside runs and
drawings, not between paragraphs), so those two cases are covered by the hand-written corpus only.
What the model still does not carry in those files (printed by the test; unchanged by this fork):
positional tabs (`w:ptab`, written as tabs), a text-wrapping break's `w:clear`, symbol characters
(`w:sym`, written as text), bookmarks on table columns (`w:colFirst`/`w:colLast`), some VML shapes,
`docProps/custom.xml`, and a mail-merge data source relationship in `settings.xml`.

## Round 2, 2. Checkpoints: a hard kill loses little

A kill that can't be caught (SIGKILL, the Linux OOM killer, and on Windows `TerminateProcess`,
which is how a supervisor, Task Manager or a closing parent ends a process there) runs no
handler, so the auto-saves above (SIGTERM, disconnect, panic, eviction) can't cover it.
**This is how Windows is covered:** while there is unsaved work, the runtime checkpoints it to the
document's recovered file every `--checkpoint-edits` edits (default 20) or `--checkpoint-secs`
seconds after the first unsaved edit (default 60), whichever comes first (0 turns either off). A
hard kill then loses at most the edits since the last checkpoint, and the next server started on
the same root reports the checkpoint as `evicted` with its path, like any recovered work.

| Change | Where | Tested by |
|---|---|---|
| The main thread counts edits (document revisions) and time; a due checkpoint is written in the background from the last published snapshot, never blocking an answer. One recovered file serves the whole unsaved stretch of a document: each checkpoint replaces it atomically, a later auto-save (SIGTERM, disconnect, panic, eviction, `close_document`) writes its final state there, and an older state never overwrites a newer one (one recovery save at a time, by document revision). The marker lists it (`checkpoint: true`). Once the document is saved, its checkpoint (never reported to the agent) and its marker entry go; a file an auto-save reported stays. `server_status` shows the policy and the last checkpoint (`checkpoints`). | `crates/mcp/src/runtime.rs` (`Checkpoints`, `Options::checkpoint_edits` / `checkpoint_every`), `crates/mcp/src/recover.rs` (`checkpoint`, `discard_checkpoint`), `apps/wordcraft-cli/src/main.rs` (`--checkpoint-edits`, `--checkpoint-secs`) | `a_hard_kill_loses_at_most_the_edits_since_the_last_checkpoint` (SIGKILL after a checkpoint: the checkpoint holds the edits up to it, the next server reports it, reopening it restores them), `checkpoints_follow_the_clock_and_go_once_the_work_is_saved` |

## Round 2, 3. Memory as the operating system counts it, on every desktop platform

| Change | Where | Tested by |
|---|---|---|
| Resident memory comes from the operating system on Linux (`VmRSS`), Windows (`GetProcessMemoryInfo`: the working set) and macOS (`task_info`: the resident size), and FreeBSD, through `memory-stats` 1.2 (MIT/Apache-2.0; its platform calls are inside the crate, so the workspace stays `unsafe_code = "forbid"`). Eviction (`--max-memory-mb`) compares that, not an estimate; the document's own size is used only where the platform says nothing (the web build). `server_status` reports `memory.rss_bytes` and `memory.rss_source`. | `crates/mcp/src/recover.rs` (`rss_bytes`, `rss_source`), `crates/mcp/Cargo.toml` | `recover::tests::resident_memory_comes_from_the_operating_system`; `memory_pressure_evicts_with_the_work_auto_saved` (reads `rss_bytes` and its source) |

Verified here on Linux (tests run); for Windows and macOS `cargo check --target
x86_64-pc-windows-gnu` and `--target x86_64-apple-darwin` pass, but this sandbox has no Windows or
macOS host, emulator or linker, so the counts were not observed running there.

## Round 2, 4. Progress on every long call, and `cancel`

| Change | Where | Tested by |
|---|---|---|
| Every call reports progress: its phase (the tool's name at least), steps done of how many where it counts them, elapsed time. Counted: `batch` (commands), `render_page` (pages), `type_text` with `paragraphs` (paragraphs), `review_edit` (operations), `export_pdf` (laying out, drawing, writing), `import_markdown` (building, headers/footers/contents), `roundtrip_check` (reading, saving and comparing). `job_status` and `server_status` (`busy.progress`) show it; a request carrying `_meta.progressToken` gets `notifications/progress` as it runs (a counted step, or once a second; the progress value only grows; `total` when known; a message with phase and time). The runtime's main loop now wakes at least twice a second during calls. | `crates/engine/src/whiq_progress.rs` (new: progress and the cancel flag, for the thread that runs calls), `crates/mcp/src/runtime.rs` (`progress_json`, `progress_notification`), `crates/mcp/src/whiq.rs`, `crates/engine/src/print.rs`, `cmd/whiq_review.rs`, `cmd/whiq_markdown.rs` | `long_calls_report_progress_and_cancel_stops_them_cleanly`; `whiq_progress::tests` |
| `cancel` (answered by the main thread at any time): stops the running call, or job `job_id`, at its next safe point. A stopped engine command returns an error and the session puts the document back as it was before it: a review edit batch, a Markdown import, a PDF export (no file written) change nothing. Calls made of several commands stop between them and keep the steps done, each whole: `batch` (the results so far, `stopped_at`), `render_page` (`continue_from`), multi-paragraph `type_text` (`typed_paragraphs`). The stopped call answers with code `cancelled` (as the job's result for a job); a call that finishes before a safe point keeps its result; a finished job answers `status: done`; an unknown one `job_not_found`. Single quick commands (open, save, one `execute`) finish: their end is the safe point. | `crates/mcp/src/runtime.rs` (`cancel`), `crates/mcp/src/whiq.rs`, `crates/mcp/src/contract.rs` (`cancelled`) | same tests (a 40 000-paragraph `type_text` job stopped part way, its typed paragraphs whole; a 4000-operation `review_edit` job stopped with nothing changed; every engine safe point, deterministically) |

## Round 2, 5. The web build

`cargo xtask wasm` (`cargo check --target wasm32-unknown-unknown` for every crate the web build
needs) failed on `wordcraft-mcp`: `ctrlc`, added in part 1, has no wasm32 platform layer. `ctrlc`
and `memory-stats` are now native-only dependencies (`[target.'cfg(not(target_arch =
"wasm32"))'.dependencies]`), the signal handler is native-only, and resident memory is `None` on
the web; a wasm-only dead-code warning on `file_access::keep_old` (the web build saves no files) is
allowed there. All 16 crates pass, with no warnings. (`crates/mcp/Cargo.toml`,
`crates/mcp/src/runtime.rs`, `crates/mcp/src/recover.rs`, `crates/engine/src/file_access.rs`)

## Round 2, 6. The font-dependent tests pass here

Both tests were run with the craft-fonts checkout (`CRAFT_FONTS_DIR`, pin 8dcdacd: Japanese,
Simplified Chinese and Arabic faces; upstream `main` adds only Thai since).

| Change | Where | Tested by |
|---|---|---|
| **RTL PDF extraction** (`wordcraft-pdf tests::right_to_left_text_extracts_in_logical_order`) was a real bug, shown by craft-fonts' Noto Sans Arabic: it draws a medial beh as two glyphs (body and dot, neither in its character map) beside a tanween mark, a cluster of three glyphs for two characters, which the writer didn't split, so «مَرْحَبًا» extracted as «مَرْحَببًا». Glyphs the map knows now take their characters and, when one character is left, every unlisted glyph shares it: the letter is read once, after its mark is put back. | `crates/pdf/src/lib.rs` (`split_clusters`) | the test (passes with craft-fonts), `a_letter_in_pieces_beside_its_mark_is_read_once` (font-independent) |
| **Myanmar** (`wordcraft-layout tests_complex::myanmar_prevowel_is_drawn_before_its_consonant`): craft-fonts has no Myanmar face, and the only one installed here is GNU Unifont, whose GSUB doesn't name `mym2`, so the shaper takes it for a Zawgyi-encoded font and leaves syllables in stored order (correctly). The test now counts only a face that names `mym2`; `FontFace::has_layout_script` reads that from GSUB. Font folders can be added with `WORDCRAFT_FONT_DIRS` (a path list, scanned first: a headless server's own fonts, or a test harness's), and `WORDCRAFT_REQUIRE_SCRIPT_FONTS=1` makes a missing font a failure instead of a skip. The harness here points `WORDCRAFT_FONT_DIRS` at Noto Sans Myanmar (OFL-1.1, from notofonts; kept outside the repository, as fonts must be) with the strict flag on: the test runs and passes. | `crates/fonts/src/fontdb.rs` (`has_layout_script`, `system_font_dirs`), `crates/layout/src/tests_complex.rs` | the test |
| A product bug the full run showed: once a generic face covering a complex script is loaded (Unifont covers almost everything, so any test or document needing a rare character loads it), Myanmar text fell back to it, never to the script's own installed font, and rendered unreordered. For a complex-script character whose best loaded face is neither one of the script's families nor named after the script, the script's installed families are loaded first (once each) and win the ranking. | `crates/fonts/src/fontdb.rs` (`search_fallback`, `system_upgrade`, `load_script_fonts`) | `a_complex_script_prefers_its_own_installed_font_over_a_loaded_generic_one` |

To run them as here: `CRAFT_FONTS_DIR=<craft-fonts checkout>` for the Arabic face,
`WORDCRAFT_FONT_DIRS=<a folder with NotoSansMyanmar-Regular.ttf>` and
`WORDCRAFT_REQUIRE_SCRIPT_FONTS=1`. Adding Noto Sans Myanmar to craft-fonts would make the
checkout alone enough.

## Parity pass (2026-10-18): one contract surface for the three craft forks

WordCraft, GridCraft and DeckCraft were built independently against the same contract; this pass
read the three MCP servers side by side and gave them one shared surface. **`CONTRACT-PARITY.md`**
(the same file in the three repositories) is the table: every contract item, what each app did
before, and the one shape all three answer with now. Where an earlier section of this file says
otherwise (an error code, a field name, a flag, a default), the parity pass and
`CONTRACT-PARITY.md` are what holds. Domain tools keep their names.

| Change | Ported from | Where | Tested by (`tests/mcp-contract/contract.rs` unless noted) |
|---|---|---|---|
| Error codes from the shared set of 18 (`contract::code::ALL`): `unknown_tool`/`unknown_command`/`job_not_found` → `not_found`, `bad_params` → `invalid_argument`, `path_refused` → `outside_root` (with `read_root`/`write_root`), `needs_app` → `unsupported`, `needs_password` → `password_required` / `wrong_password`, `parse_error` → `invalid_request`; `locked`, `disk_full`, `too_large` classified; the error text block is `[code] reason` / `next_step: …`; `recovered` → `recovered_path`, `kept_previous` → `previous_files_renamed: [{path, previous}]` + `notice` | GC, DC | `crates/mcp/src/contract.rs`, `whiq.rs`, `whiq_review.rs`, `runtime.rs` | every call: `client::check_shape` checks the code is in the shared list; `errors_carry_code_reason_and_next_step`, `saves_are_confined_atomic_and_never_silently_overwrite` |
| `job_status` in the shared shape (`status`, `progress` 0..1, `stage`, `steps`, `stages`, `retry_after_ms`, `result` or `error`; a finished job's pictures as content); `list_jobs`; `job_status` without an id lists the jobs; unknown job → `not_found` + `closest` | DC (stages), GC | `crates/mcp/src/runtime.rs` (`job_value`, `job_result`), `crates/engine/src/whiq_progress.rs` (`stages`, `overall`) | `a_long_call_becomes_a_job_and_others_get_busy`, `long_calls_report_progress_and_cancel_stops_them_cleanly`, `runtime::tests` |
| `--busy-after-ms` (300): a call arriving while another runs waits in order for that long, then answers `busy` (with `running`, `job_id`); `--open-job-mb` (20, decimals): a big `open_document` is a job at once; `async: true` (`background` still read) | GC, DC | `runtime.rs` (`Waiting`, `dispatch!`, `is_big_open`), `apps/wordcraft-cli/src/main.rs` | `a_big_open_is_a_job_and_pipelined_calls_wait_their_turn`, `a_long_call_becomes_a_job_and_others_get_busy` |
| `cancel` answers `{cancelled, status, job_id, tool, next_step}` (`not_running` when idle), takes `queued` (drops waiting calls); a cancelled `batch` or multi-paragraph `type_text` puts the document back as it was before the call (`rolled_back`), through `Backend::begin_call` / `rollback_call` (`Session::edit_snapshot` / `restore`) | GC (rollback), DC (`queued`) | `runtime.rs` (`cancel`), `whiq.rs`, `backend.rs`, `lib.rs` | `long_calls_report_progress_and_cancel_stops_them_cleanly` (a 40 000-paragraph job and a 20 000-command batch, each undone whole) |
| Eviction: `--idle-evict-secs` and the `evict` tool (for a supervisor) join memory pressure; a call that needs the document answers `evicted` (`recovered_path`, `original_path`) until one is opened or started; `server_status.evicted` lists it | GC, DC | `server.rs` (`evict`, `whiq/evict`), `runtime.rs` | `idle_eviction_and_evict_auto_save_and_name_the_file`, `memory_pressure_evicts_with_the_work_auto_saved` |
| Recovered files: `<name>.recovered-<YYYYMMDD-HHMMSS>.docx` (was `…T193012Z`); the write root is scanned at start and the files are named on the next answer (`recovered_files: [{path, reason, original, at}]`, once) instead of failing that call with `evicted`; the marker stays only for checkpoint bookkeeping; `initialize` names them too | GC, DC | `recover.rs` (`stamp`, `entry`, `scan`), `server.rs` (`with_shared`), `runtime.rs` (`announce`) | `sigterm_auto_saves_and_the_next_call_names_the_file`, `a_hard_kill_loses_at_most_the_edits_since_the_last_checkpoint` |
| `server_status` in the shared shape: `documents`, `current_call`, `memory {rss_bytes, committed_bytes, limit_bytes, measured, source}`, `fonts {source, faces, families, default, arabic}`, `recovered_files`, `evicted`, `checkpoints {every_edits, every_secs, pending_edits, writes, files}`, `idle_ms`, `calls`, `busy_replies`, `limits` | GC (`fonts`), DC (`memory`, `current_call`) | `runtime.rs` (`status_json_with`, `fonts_json`), `recover.rs` (`committed_bytes`, `rss_source`) | `oversized_results_are_trimmed_with_continue_from`, `memory_pressure_evicts_with_the_work_auto_saved`, `smoke.sh` |
| Forgiving inputs: argument synonyms (`file`→`path`, `job`→`job_id`, `offset`→`continue_from`…), enumerated values in any case, a list given as `"a, b"`, a number or boolean as a list of one | GC, DC | `contract.rs` (`ARG_SYNONYMS`, `coerce`) | `contract::tests::arguments_are_forgiving` |
| A save names the caller (or `--author`) as the document's creator when it has none | GC, DC | `whiq.rs` (`call_tool`) | `tracked_changes_and_comments_carry_the_caller` |
| Annotations: `list_jobs` read-only; `cancel` and `evict` not destructive, idempotent | — | `whiq.rs` (`ann`) | `annotations_say_what_each_tool_does` |
| `.cargo/config.toml` points `CRAFT_FONTS_DIR` at `../craft-fonts` for local builds | GC, DC | `.cargo/config.toml` | — |
| `whiq-release.yml` and `engines.lock.example` (below) | — | `.github/workflows/whiq-release.yml`, `engines.lock.example` | the workflow runs the contract suite and `smoke.sh` on the built binary |

### Fonts: one craft-fonts pin for the three forks

The three upstream `release.yml` files pin different craft-fonts commits (WordCraft 8dcdacd,
GridCraft abb8331, DeckCraft 43913056); the WHIQ forks now pin one:
**`43913056ce82a3fdad0ef69f6b88d1dc922a8104`**, the only one with the Latin presentation fonts
GridCraft and DeckCraft require. WordCraft reads only `fonts/manifest.txt`, which is byte for byte
the same at 43913056 as at 8dcdacd (Shippori Mincho, BIZ UDPGothic, BIZ UDMincho, Noto Sans CJK SC,
Noto Sans Arabic), so the embedded faces are unchanged. Verified here: `cargo build --release -p
wordcraft-cli` with `CRAFT_FONTS_REQUIRED=1` and `CRAFT_FONTS_DIR` at 43913056 succeeds, and its
tests pass with it (Test status below). The upstream `release.yml` is not modified (it still
says 8dcdacd for upstream's own releases).

Release recipe (the WHIQ build):

```sh
git clone https://github.com/storytold/craft-fonts ../craft-fonts
git -C ../craft-fonts fetch origin 43913056ce82a3fdad0ef69f6b88d1dc922a8104
git -C ../craft-fonts checkout --detach 43913056ce82a3fdad0ef69f6b88d1dc922a8104
CRAFT_FONTS_DIR=$PWD/../craft-fonts CRAFT_FONTS_REQUIRED=1 cargo build --release -p wordcraft-cli
WORDCRAFT_CLI=$PWD/target/release/wordcraft-cli CRAFT_FONTS_DIR=$PWD/../craft-fonts cargo test --release -p wordcraft-cli --test mcp_contract
tests/mcp-contract/smoke.sh target/release/wordcraft-cli
```

### Release workflow

Hardened (2026-10-20, as GridCraft's 13025be and the P6 clone's de992a2): a published asset is never
replaced (no `--clobber`: a re-run on a tag whose release already has files fails clearly; a release
made empty on the Releases page still gets its files); a `plan` job resolves the ref (a dispatch
naming a tag that already exists builds that tag, a new tag the dispatched commit), every checkout
uses it, and the release `--target` and `BUILD.txt` name `git rev-parse HEAD`; the archives are
reproducible (tar sorted, the commit's mtime, owners 0/0, `gzip -n`; the Windows zip written by an
inline Python `zipfile` with sorted entries and fixed dates and modes).

`.github/workflows/whiq-release.yml` (new; the upstream `release.yml` is untouched): on a tag
`whiq-v*` (or Run workflow, with an optional tag to publish) it builds only `wordcraft-cli`, for
`x86_64-unknown-linux-musl` (static: the host's glibc does not matter) on ubuntu-22.04 and
`x86_64-pc-windows-msvc` (static C runtime) on windows-2022, with craft-fonts checked out at the
pin and `CRAFT_FONTS_REQUIRED=1`; runs the contract suite against the built binary on both
(`WORDCRAFT_CLI`), and `smoke.sh` plus a "statically linked" check on Linux; and publishes a GitHub
release with `wordcraft-cli-<tag>-linux-x86_64.tar.gz`, `wordcraft-cli-<tag>-windows-x86_64.zip`
(binary, licences, the embedded fonts' licences, `CONTRACT-PARITY.md`, `WHIQ-CHANGES.md`,
`BUILD.txt`), `SHA256SUMS` and `engines.lock`. Actions are pinned by commit (checkout,
rust-toolchain, rust-cache, as in upstream CI) or by major (upload/download-artifact); no
signing; no secrets (the job's own `GITHUB_TOKEN` publishes). `engines.lock.example` at the root
shows the JSON the platform's build script reads: a list of `{app, tag, file, sha256}`, one per
archive; the release's `engines.lock` is that file with the real hashes.

The musl build was run here: `cargo build --release --locked -p wordcraft-cli --target
x86_64-unknown-linux-musl` gives a `static-pie linked` 84 MB binary; the contract suite (22/22,
`WORDCRAFT_CLI` set to it) and `smoke.sh` pass on it.

## Platform pass (2026-10-20): literal text, OLD_ off, protocol errors, file arguments

Four gaps the platform worked around (escaping every ASCII punctuation mark of user text for
`import_markdown`, injecting `overwrite: true` into every save, parsing `[code] reason` text, and
guessing document arguments from tool names) are closed in the engine.

| Change | Where | Tested by |
|---|---|---|
| `import_markdown` / `file.importMarkdown` take `blocks` instead of Markdown: the document as structured blocks whose text is taken literally — no Markdown is read, leading spaces, tabs, line breaks (`\n`) and every other character stay as given (carriage returns and the other control characters a Word file can't hold are left out). A block is a string (a paragraph), `{type: "paragraph", text?, runs?: [string \| {text, bold?, italic?, underline?, strike?, color?, size?, font?}], style?: name or id, heading?: 1-6}`, `{type: "heading", level, text}`, `{type: "table", rows: [[cell]], header?: true}` (a cell is a string or a paragraph; the first row is the header row, shaded, bold and repeated, unless `header: false`) or `{type: "page_break"}`. The cover, header, footer, contents and theme apply as to Markdown; no marker is read in the text; an unknown style is a warning; a malformed block is `invalid_argument` naming it (`blocks[3].rows[0]`). The blocks go through the formats crate's flow model (`wordcraft_formats::model::to_doc_in`), as Markdown does. | `crates/engine/src/cmd/whiq_markdown.rs` (`literal_flow`), `crates/mcp/src/whiq.rs` | `whiq_markdown::tests::blocks_keep_user_text_exactly`; `blocks_import_user_text_verbatim` (contract suite: the saved `.docx` keeps leading spaces, breaks and every character, and reads back the same) |
| `--automation-no-old-copies`: saves and exports replace files, with no `OLD_` copy and no `previous_files_renamed` (the platform keeps the backups); `server_status.limits.old_copies` says which. Without the flag nothing changes. | `apps/wordcraft-cli/src/main.rs`, `crates/mcp/src/whiq.rs` (`Limits::keep_old`), `runtime.rs` | `old_copies_can_be_turned_off_for_a_supervisor` |
| Protocol errors the worker answers (an unknown method, `tools/call` without a name, `resources/read`, an invalid message) carried only `message`; they now carry `{code, reason, next_step}` in `error.data` like the runtime's. Every tool error already had `isError` with `structuredContent.error`. | `crates/mcp/src/server.rs` (`error`) | `errors_carry_code_reason_and_next_step` |
| `tools/list` names the files a tool reads: `_meta: {"whiq/files": {"read": [argument names], "opens": bool}}` on `open_document` and `import_markdown` (`path`, opens), `new_document` (opens), `roundtrip_check` (`path`) and `compare_documents` (`revised`, `original`). `read` are the arguments naming existing files the call reads; `opens` that the call opens or starts the document (the file of the first `read` argument when given). | `crates/mcp/src/whiq.rs` (`files_meta`) | `annotations_say_what_each_tool_does` |

Also: a `collapsible_if` that Rust 1.97's clippy reports in the contract client (`plain_path`) is collapsed.

Test status (Linux x86_64, craft-fonts 43913056): `cargo test --workspace --no-fail-fast` runs 2830
tests: 2827 pass, 2 are ignored upstream, and the same one fails for want of a GPU
(`wordcraft-ui-egui objects::tests::a_dragged_shape_leaves_the_text_behind_it`); `cargo clippy
--workspace --all-targets -- -D warnings`, `cargo fmt --check`, `cargo xtask layers`, `assets` and
`wasm` pass; `cargo build --release --locked -p wordcraft-cli` (`CRAFT_FONTS_REQUIRED=1`) succeeds,
and against that binary the contract suite passes 24/24 and `smoke.sh` passes.

## Document handles, and a release that publishes whole (2026-10-20, whiq-v0.7.1)

A platform export (`import_markdown` → `save_document`) sent to the chat's wordcraft process
replaced the document the user had open there, unsaved work included. Now each process holds
several documents, as GridCraft and DeckCraft do.

| Change | Where | Tested by (`tests/mcp-contract/contract.rs`) |
|---|---|---|
| `open_document`, `new_document` and `import_markdown` answer with `document: "doc-<n>"`. The document open before stays open beside the new one under its own handle (a blank, untouched one is reused), and a failed open leaves things as they were. Every document tool takes `document` (the handle, or its number) and acts on that document; the document active before comes back after the call. The opened one becomes active. `server_status.documents` lists every open document with its `document` handle, the active one first. `close_document {document?, discard?}` closes one document; another open one (or a blank one) becomes active. It refuses unsaved changes (`failed`) unless `discard: true`; it no longer auto-saves on close. An unknown handle is `not_found` with `open_documents` and `closest`; with `--connect` a handle is `not_available`. | `crates/mcp/src/lib.rs` (`Headless`: one `Session` per document), `backend.rs`, `whiq.rs` (`call_tool`, `OPENS_DOCUMENT`) | `document_handles_keep_an_export_apart_from_the_open_document` |
| Every open document's unsaved work is kept. SIGTERM, the client hanging up, a panic, eviction (`evict`, idle, memory) and checkpoints cover each dirty document, each in its own `<name>.recovered-<stamp>.docx` (`evicted` lists them all; the `evicted` error carries `recovered_paths`). A document set aside is checkpointed as soon as it holds work no checkpoint has. | `recover.rs` (recovered files and saved states per document), `runtime.rs` (`autosave_shared`, `Checkpoints`), `server.rs` (`evict`) | same test (hang-up, `evict`); `a_hard_kill_keeps_a_checkpoint_of_every_open_document` |
| `whiq-release.yml` publish: whiq-v0.7.1's first run failed on `HTTP 422 ReleaseAsset.name already exists` for the Windows zip. The run held only two archives, one per glob, so the cause was not a duplicate match. The zip's upload reached GitHub, but its answer did not; gh retried it and got 422, then deleted its draft, so no tag or release was left behind. Now the release is created as a draft without files, and each file is uploaded on its own. After any failed upload the file on the release is checked: it is kept when it is this file (size and sha256). On a draft only, an incomplete one is removed and uploaded again; on a published release a different file fails the run. The draft is published once every file is there. | `.github/workflows/whiq-release.yml` | the upload function run locally against a stubbed `gh` (upload failed but arrived; a partial file on the draft; a different file on a published release) |

## File-size pass (2026-10-21): long documents in a few pages of memory, nothing cut in silence

The owner's rule: no tool is limited by file size. Measured over MCP stdio with the audit's driver
(`--max-memory-mb 400`, RSS of the process), on a 1,343-page document (38,325 paragraphs, 1 M words):

| Call | Before (whiq-v0.7.1) | After |
|---|---|---|
| `inspect_document` | 975 MB, then the document is evicted | 114 MB, stays open |
| `render_page` page 900 | 1,826 MB, then evicted | 111 MB (pagination stops after the page) |
| `export_pdf` (1,343 pages) | (evicted before it) | 980 MB transient, 105 MB after; stays open (F7, below: laid out and written a page at a time) |
| inspect past block 2,000 | unreachable (the engine answered the first 2,000 blocks, in silence) | every block, by `continue_from` |
| 60 pictures, 119 MB `.docx` (`--max-memory-mb 400`, debug build): open / `save_document` / `render_page` | (not re-measured on this file: the pictures and the whole package were held in memory) | 71 / 72 / 179 MB; 65 MB of pictures in spill files; the saved file holds all 60 pictures byte for byte |

| Change | Where | Tested by |
|---|---|---|
| **Page windows.** `LayoutOptions::window` (`PageWindow {first, last, stop}`): pages outside the window give their lines back as soon as they are finished and the paragraph cache is emptied with them; with `stop`, pagination ends after the window (unless the document shows page totals, `shows_page_totals`). `Session::export_layout_window`, `Session::page_count` (counted holding a few pages, remembered per revision), command `document.pageCount`. `render_page` lays out the page it draws this way and counts pages with `document.pageCount` (it used to lay the whole document out twice: `document.layout` for the count, then the print layout). | `crates/layout/src/lib.rs`, `crates/engine/src/session.rs`, `cmd/file.rs`, `crates/mcp/src/lib.rs`, `whiq.rs` | `layout` `tests_window` (count = full layout's pages; the window page equal to the full layout's; nothing else kept) |
| **`inspect_document` reads a window of blocks** (`document.inspect {offset, limit}`; the answer has `totalBlocks`, `offset`, `nextOffset`) and the continuation is absolute; its page count comes from the cached editing layout or the low-memory count — it no longer lays the whole document out. | `cmd/file.rs` (`inspect`), `mcp/src/whiq.rs` (`trim_window`) | `contract.rs` `inspect_document_reaches_every_block_and_export_text_writes_it_all` |
| **`export_text`** (new tool, command `document.textToFile`): the whole body text as a UTF-8 file, any length. | `tools.rs`, `whiq.rs`, `cmd/file.rs` | same test |
| **Caches go before the document.** Past `--max-memory-mb` after a call, the layouts and decoded pictures are released first (`Backend::release_caches`, `wordcraft_render::release_caches`) and the document is closed only if that is not enough. | `mcp/src/server.rs` (`publish`), `lib.rs`, `render/src/lib.rs` | the measurements above |
| **A save is never lost to an eviction**: `save_document` (or `execute` `file.save` / `file.saveAs`) of a closed document writes its auto-saved copy (or unchanged original) where asked, byte for byte (`saved_from`, `evicted`, `next_step`), through the same atomic, `OLD_`-keeping write (`io::write_file_with`). | `mcp/src/server.rs` (`save_evicted`), `engine/src/io.rs`, `io/safe_save.rs` | `contract.rs` `a_save_after_a_memory_eviction_writes_the_auto_saved_work` |
| **A `.docx` is read from its file, part by part**: `read_reader`; a part is inflated when the reader needs it and a picture is handed over without a second copy (`Package::take`). The package limits (256 MB a part, 512 MB in all, 20,000 entries, 8 M XML elements a part) are floors; the working limits are shares of the memory budget (half / twice / one entry per KB / one element per 64 bytes). A limit reached fails the open with the numbers and the route ("the platform's engine memory limit (WHIQ_ENGINE_PROC_MB) …, or compress the pictures in Word"), never a skipped part. Files read whole (other formats) may be the size of the budget (was a fixed 2 GB). | `crates/docx/src/package.rs`, `read/mod.rs`, `xml.rs`, `flat.rs`, `wordml2003.rs`; `engine/src/io.rs`; `crates/doc/src/memory.rs` | `package` `whiq_parts_inflate_on_use_and_a_limit_reached_is_reported`, `decompression_bomb_is_rejected`, `memory` tests |
| **Legacy `.doc`**: the 1 GB stream limit and the 64 M-character ceiling are floors (the whole budget / one character per 16 bytes of it); a text walk that runs out of its budget (a damaged file repeating its text) fails with the reason instead of opening part of the document in silence. | `crates/docbin/src/lib.rs` | docbin tests |
| `--max-memory-mb` sets the readers' budget (`wordcraft_doc::memory::set_budget`). | `apps/wordcraft-cli/src/main.rs` | — |
| **Pictures past their share live on disk** (F6). A document keeps its pictures in memory up to an eighth of the memory budget (at least 32 MiB); the next ones (from 256 KB) are inflated straight from the zip into spill files (a folder `pid-<pid>` of its own under `wordcraft/spill` in the user's data folder, not the temporary one that cleaners empty; `WORDCRAFT_SPILL_DIR` moves the base) and read back one at a time only when drawn, decoded, exported or crop-edited (`MediaMap`: `get`, `byte_len`, `head`, `pin`, `copy_to`; the decoded-picture cache keys on the picture's identity, not its bytes). A picture is no longer counted against, or refused by, the package's part and total limits (a ratio guard, 1,000:1 above 256 MB, stays for bombs). A `.docx` / `.docm` / `.dotx` / `.dotm` save streams into the file (`wordcraft_docx::write_to`, from `io::save_path_with`, with the same root check, atomic replace and `OLD_` policy): the XML parts are built in memory, the pictures stream from their spill files into the zip (zip64 above 4 GiB), and the bytes are those of the in-memory writer. A spill file goes with the last document or snapshot holding it, and stays open while its picture is cold (a cleaner deleting it does not take the picture); a picture that cannot be read back is noted (`MediaMap::load_failure`) and every save or export refuses instead of writing it empty. A process holds a lock on its folder for its life; start-up removes the folders of killed processes (their lock is free), never a live process's whatever its age, and the process's own at SIGTERM. | `crates/doc/src/media.rs`, `crates/docx/src/package.rs` (`take_into`, `zip_into`), `read/mod.rs`, `write/mod.rs`, `crates/engine/src/io.rs`, `crates/render/src/lib.rs`, `crates/layout/src/lib.rs`, `apps/wordcraft-cli/src/main.rs` | `media` tests; `package` `whiq_a_picture_is_handed_to_the_media_map_past_the_part_limit`; `docx` `media_spill.rs`; `engine` `media_save.rs` |

| **PDF, ODT and RTF exports stream** (F7). `wordcraft_layout::layout_streaming` paginates once and hands each page to a sink the moment nothing can change it (the last two pages stay open: notes carry, columns balance), with its header, footer, mirrored margins and turned text done, and the page is dropped after the sink returns; a document that shows page totals is counted first (windowed, holding a few pages). `wordcraft_pdf::export_streaming` draws each page into the PDF as it arrives (`export` and `file.printPdf` use it: an `export_pdf` of whole pages in order, any range, odd or even pages); links to a bookmark further on are resolved by a first pass that only records where the bookmarks are; the outline and tag tree are completed after the last page. The PDF is byte for byte the one the whole layout gives. It falls back to the whole layout, said in the doc comments, for Print Markup balloons, page totals in the body of a document with footnotes numbered again on each page, headers or footers that refer to the page of a bookmark (`PAGEREF`), and an order of pages that is neither ascending nor the same ascending list over again. Copies stream too: a page printed more than once in a row is drawn that many times as it comes, collated copies are one pass over the document each (`split_passes`). The 5,000-page limit of a PDF print job is gone (it stays for the native print dialog). Krilla holds the finished pages (compressed) and the pictures until it writes the PDF, so memory grows by about 24 KB a page (the layout it replaces was about 330 KB a page). An ODT (`odt::export_to`) and an RTF (`rtf::export_to`) save straight into the file: a picture kept on disk is not read back into the export model (`Img::disk`, `media::Picture`) but copied from its file into the package or written as hex a piece at a time (a picture in another format than PNG or JPEG is decoded to be re-encoded as PNG for RTF, one at a time). | `crates/layout/src/lib.rs`, `hit.rs` (`piece_caret`), `crates/pdf/src/lib.rs`, `crates/engine/src/print.rs`, `io.rs`, `crates/doc/src/media.rs`, `crates/formats/src/model.rs`, `odt.rs`, `rtf.rs`, `html.rs` | `layout` `tests_stream` (the same pages as the whole layout: headers, footers, NUMPAGES, mirrored margins, title page, odd/even, sections, notes, tables, balanced columns); `pdf` `a_streamed_pdf_is_the_pdf_of_the_whole_layout` and range tests; `engine` `pdf_stream.rs`; `formats` `stream_pictures.rs` |

F7 measured (`file.printPdf`, one process each, debug build, documents of 150-character paragraphs):

| Pages | Whole layout (before) | Streamed (after) | The document alone |
|---|---|---|---|
| 1,351 (20,000 paragraphs) | 485 MB peak | 108 MB peak | 62 MB |
| 2,229 (33,000 paragraphs) | 786 MB peak | 164 MB peak | 96 MB |

Not done: a picture decodes whole to be drawn (one at a time), and Krilla keeps the pictures of a PDF
in memory until it writes it, so a PDF of many large pictures still holds them. The XML of the
document body is held in memory while it is read (limits: a share of the budget, reported with the
route).

## Preview, reading and bulk edits from the engine (2026-10-30, whiq-v0.7.3)

The owner's decision (third ledger, item 13): the platform's Preview tab is drawn by the engines,
not by the platform's own renderers (mammoth for Word), and its `read_document` reads Word files
through the engine. WordCraft now draws the preview from its own document model and gives agents
the document as Markdown, both in parts for any size, and takes structural edits (tables, pictures,
comments, sections, styles) in the same batches as text edits.

| Change | Where | Tested by |
|---|---|---|
| **`render_preview`** (new tool; command `document.preview`; CLI `wordcraft-cli preview <file> <out.html>`): one self-contained HTML page in the shape the platform's previewer returned (`<!DOCTYPE html>`, `.file-head`, `.page`, `.warn`, the same colours; nothing fetched), drawn from the model: paragraph and character styles resolved (fonts with open substitutes, sizes, colours, bold, italic, underline styles, strike, highlight, caps, spacing), headings as `h1`–`h6` with `data-style`, list labels counted as Word counts them (across parts), tables with column widths, `colspan` / `rowspan` from merged cells, cell shading, borders (cell, table-style region, table, inside), padding, vertical alignment, header rows repeated; pictures as data URIs (cropped, floated; TIFF and other raster formats as PNG; a metafile as a labelled placeholder), charts and diagrams as inline SVG from their drawing items, shapes as SVG, text boxes as boxes after their paragraph, equations as MathML, ruby; each section's page size and margins, headers and footers (first-page ones, inherited ones) on every sheet, page breaks, page-break-before and section breaks as new sheets, columns, page colour and watermark; tracked insertions, deletions, moves, formatting changes and paragraph marks marked with author and date (`markup: false`: as if accepted); comments highlighted with `[C1]` marks and listed with their replies; footnotes and endnotes numbered and listed; right-to-left paragraphs (`dir="rtl"`, set or from the first strong character; alignment by start and end). **Parts:** `part` of a plan that takes top-level blocks in order until `part_size` characters of text (default 200,000) or `picture_budget` bytes of pictures (default 12 MB); a table larger than a part is split between rows with its header rows repeated; or a window: `pages` (the blocks starting on those printed pages, laid out a few pages at a time) or `section`. The answer: `part`, `parts`, `next_part`, `blocks {from, to, total}`, `rows`, `stats` (paragraphs, headings, tables, pictures, pictures omitted, picture bytes, insertions, deletions, format changes, comments, footnotes, endnotes, characters); the page is in `structuredContent.html` and not repeated in the text block. `path` draws a file without opening it (the open documents untouched). Read-only; never trimmed (parts bound it). | `crates/formats/src/whiq_preview.rs` (new), `crates/engine/src/cmd/whiq_preview.rs` (new), `crates/mcp/src/whiq.rs`, `apps/wordcraft-cli/src/main.rs` | `whiq_preview::tests` (headings and styles, runs, a table with merged cells, a picture, tracked changes, comments and replies, Arabic, lists across parts, a long document in parts with a split table, headers / footers / page breaks, hostile numbers); `cmd::whiq_preview::tests`; contract `render_preview_and_export_markdown_draw_the_document_in_parts` |
| **`export_markdown`** (new tool; command `document.markdown`; CLI `wordcraft-cli markdown <file> [out.md]`): the same walk as Markdown for reading: `#` headings, list labels as numbered (`1.`, `a)`, `-` for bullets, indented by level), GFM tables (merged cells noted under the table, nested tables after it), `**bold**`, `*italic*`, `~~strike~~`, links, `![alt](picture:name WxHpt)`, footnotes `[^1]`, headers and footers as `> **Header:**`, page breaks as `<!-- pagebreak -->` (what `import_markdown` reads); with markup (default) tracked changes and comments in CriticMarkup: `{++inserted++}`, `{--deleted--}`, `{==commented text==}{>>C1 Author (date): text \| reply: …<<}`. In parts of `part_size` characters (default 40,000, **no upper limit**), never trimmed by `--max-result-bytes`; `path` wrote the Markdown to a file (changed in whiq-v0.7.4, below: `path` reads, `out` writes). | same files | same tests; `cmd::whiq_preview::tests::markdown_goes_to_a_file_whole_or_in_parts_of_any_size` (the parts put together are the whole document) |
| **Structure in `review_edit`**: `set_style {anchor, style}`, `insert_table_row {table (1-based) \| anchor, row?, before?, cells}`, `delete_table_row {table \| anchor, row?}`, `set_cell {table \| anchor, row, col, text}`, `delete_table`, `delete_picture {index \| alt \| anchor}`, `delete_comment {id \| anchor}`, `delete_section_break {section}`, in the same all-or-nothing batch as the text operations (tracked where Word tracks them: cell text, deleted rows and pictures). | `crates/engine/src/cmd/whiq_review.rs`, `review.rs` (`comment_at_caret` visible to it), `crates/mcp/src/whiq_review.rs` | contract `an_agent_works_a_word_document_like_a_person_in_word`, `hundreds_of_edits_go_in_one_call` |
| **Bulk**: one `review_edit` call applies a list of operations (up to 10,000), one `batch` call runs a list of commands; both are undone whole by `cancel`. Measured over MCP stdio, debug build, a document of 20,000 paragraphs: a replace-all of 20,000 matches **71 s → 1.1 s**; 150 paragraph inserts 17 s → 5.6 s; 149 comments 18 s → 6.4 s; 300 mixed operations in one call **105 s → 12.9 s**; at the test's size (200 paragraphs) 300 operations take about 0.3 s and 300 batch commands 0.14 s. Three costs were per match or per operation over the whole document, and are gone: (1) every match's tracked deletion listed every paragraph path of the story (`Document::paths_between`, now direct for a range inside one paragraph); (2) every match's typing scanned the story twice for content controls (`controls::prepare_edit`, `check_deletions`): a text operation in a body that has no content controls, checked once per operation, skips them (`assume_no_controls`, a guard restored on drop; a locked control still refuses, test `a_locked_content_control_still_refuses_a_replace_all`); (3) every operation rebuilt the visible text of the whole document, and the change report built a whole document (with its style sheet) for each change's text: the visible text is kept per paragraph revision for the batch (`VIS_CACHE`), and a change inside one paragraph reads its text from the paragraph (`range_text`). Still per operation: finding the anchor scans the document's text (about 35 ms an operation at 20,000 paragraphs, debug build). | — | `hundreds_of_edits_go_in_one_call` (300 review operations: a replace-all of 200 places, 100 paragraphs, 100 comments, 98 table rows and a cell; 300 commands in a batch) |

The agent's checklist (owner, 2026-10-30): every row is tested on a real `.docx`, saved and
opened again, in `an_agent_works_a_word_document_like_a_person_in_word`.

| Capability | Tool (and arguments) | Tested in `an_agent_works_a_word_document_like_a_person_in_word` unless noted |
|---|---|---|
| READ text in order, headings, lists | `export_markdown` (parts of any size), `get_text`, `export_text` | order of `# Site report` < `## Rooms` < the table; `1. Inspect the stair` / `2. …` |
| READ tables | `export_markdown` (GFM, merged cells noted), `inspect_document` | `\| Hall \| 40 m² \|`; merged cells: `whiq_preview::tests::tables_keep_merged_cells_shading_and_borders` |
| READ footnotes / endnotes | `export_markdown` (`[^1]` and `[^1]: …`) | `[^1]: Checked on 30 October.` |
| READ headers / footers | `export_markdown` (`> **Header:**`, `> **Footer:**`) | `Acme Survey`, `Page …` |
| READ comments | `export_markdown` (`{==…==}{>>C1 author: text<<}`), `list_changes` (`comments`) | `Before winter` |
| READ tracked changes | `export_markdown` (`{++…++}`, `{--…--}`), `list_changes` | the replace of `m²` and the later accept / reject |
| READ pictures with alt text and captions | `export_markdown` (`![alt](picture:name WxHpt)`, the caption paragraph after it) | `![Floor plan]`, `![Site photo]` |
| READ fields | field results in `export_markdown` / `render_preview` (TOC entries, `Page 1 of 1`) | the TOC field's entries, the footer's page fields |
| READ styles | `inspect_document` (`blocks[].style`), `render_preview` (`data-style`) | `Heading1`, `Heading2` |
| READ a picture of a page | `render_page` (PNG at a DPI), `render_preview` (HTML) | page 1 at 40 dpi; the preview's stats (1 footnote, 1 comment) |
| CREATE paragraphs, headings | `review_edit` `insert_paragraph {style}`, `type_text {paragraphs}`, `import_markdown` | `Actions` (Heading 2), `Appendix` (Heading 1) |
| CREATE tables | `execute insert.table`, `import_markdown` | a 2×2 table filled with `set_cell` |
| CREATE pictures | `execute insert.picture {path, alt}`, `import_markdown` | `Site photo` |
| CREATE comments | `review_edit` `comment` | `Before winter` |
| CREATE sections | `execute layout.break {kind: nextPage}` | the `Appendix` section starts a new page |
| CREATE a table of contents | `execute references.toc` | the TOC's entries in the Markdown |
| CREATE footnotes | `execute references.footnote {text}` | `[^1]` |
| EDIT text | `review_edit` `replace` / `insert` / `delete` (tracked or not) | `insert " and dry"` (tracked) |
| EDIT styles | `review_edit` `set_style`, `execute para.style` | `Appendix` → Heading 2 |
| EDIT tables | `review_edit` `insert_table_row`, `set_cell` | `\| Lab \| 9 sq m \|`, `\| Store \| 7 sq m \|` |
| EDIT accept / reject tracked changes | `accept_changes` / `reject_changes` (ids, author, kind, all) | ` and dry` rejected, the `sq m` replaces accepted |
| EDIT in batches | `review_edit` (up to 10,000 operations), `batch` | `hundreds_of_edits_go_in_one_call` (300 + 300) |
| DELETE paragraphs | `review_edit` `delete_paragraph` | `Obsolete paragraph` gone after save and reopen |
| DELETE table rows | `review_edit` `delete_table_row` | the `Office` row gone |
| DELETE pictures | `review_edit` `delete_picture {alt \| index \| anchor}` | `Site photo` gone |
| DELETE comments | `review_edit` `delete_comment {id \| anchor}` | no `{>>` left |
| DELETE sections | `review_edit` `delete_section_break {section}` | no section break left |
| SEARCH find text → locations | `find_anchor` (exact / case / typography / fuzzy, paragraph and path) | `Office` → its path in the table |
| SEARCH find and replace, tracked | `review_edit` `replace {occurrence: "all"}` | `m²` → `sq m`, 3 matches |
| SEARCH find and replace, not tracked | `review_edit {tracked: false}`, `execute edit.replaceAll` | `gutter` → `downpipe` |

Test status (Linux x86_64, debug build, no craft-fonts checkout on this machine; the release
workflow runs the same suites with the pinned fonts): `cargo test --lib` of `wordcraft-doc` (150),
`wordcraft-formats` (146), `wordcraft-engine` (636, `hostile_params_never_panic` among them) and
`wordcraft-mcp` (18) pass; `wordcraft-cli` unit tests 16/16 and the contract suite 32/32 (three new);
`cargo clippy -D warnings` and `cargo fmt --check` on the touched crates, `cargo check -p
wordcraft-engine --target wasm32-unknown-unknown` and `cargo xtask layers` pass.

Not done: a metafile picture (EMF/WMF) is a labelled placeholder in the preview (browsers do not
draw them; the PNG pages of `render_page` do); page windows give the blocks that start on those
pages (a block running on from the page before is in the earlier window); the preview's sheets are
the document's page and section breaks, not its laid-out pages (one sheet can hold many printed
pages; `render_page` shows the printed pages).

## Preview fixes (2026-10-31, whiq-v0.7.4)

| Change | Where | Tested by |
|---|---|---|
| **Symbol and Wingdings bullets show as Word shows them** in `render_preview` and `export_markdown`. Word writes a bullet in Symbol or Wingdings as a private-use code (U+F0B7, U+F0A7, U+F0D8…), which a browser without those fonts (they are proprietary) drew as an empty box. List labels and runs in Symbol, Wingdings, Wingdings 2, Wingdings 3 and Webdings are shown as the Unicode characters of `wordcraft_doc::symbol_fonts` (the full tables the layout already uses: • ▪ ⮚ ❖ ✓ …), in fonts that have them (`Segoe UI Symbol`, `Noto Sans Symbols 2`, `DejaVu Sans`), never in a `Symbol` / `Wingdings` font-family; the label's font is the paragraph mark's with the level's over it, as layout draws it; the second-level `o` in Courier New is shown as ◦; a private-use bullet in another font is read as Symbol, else Wingdings. In Markdown every bullet level is a `- ` item whatever its glyph. `render_page` already drew them through the layout's mapping (checked on the platform's report). | `crates/formats/src/whiq_preview.rs` (`symbol_text`, `label_text`, `font_family`) | `whiq_preview::tests::symbol_and_wingdings_bullets_show_as_word_shows_them` |
| **`export_markdown {path}` reads the file, as `render_preview {path}` does** (and as GridCraft's and DeckCraft's `export_markdown`): the file is opened in a scratch session and never written; the open documents are untouched; the answer names it (`read`). The Markdown goes to a file with **`out`** (command `document.markdown {out}`, CLI `wordcraft-cli markdown <file> [out.md]`); `out` naming a document file (`.docx`, `.dotx`, `.docm`, `.dotm`, `.doc`, `.dot`, `.odt`, `.rtf`) or the document being read is refused (`invalid_argument`). Before, `path` was the output: an agent reading `contract.docx` with it wrote the Markdown over the file (kept only as `OLD_contract.docx`). The argument synonyms `output` and `destination` now mean `out` for a tool that has both `path` and `out`, and `path` elsewhere as before. | `crates/mcp/src/whiq.rs`, `crates/mcp/src/contract.rs` (`normalise_args`), `crates/engine/src/cmd/whiq_preview.rs` (`check_out`), `apps/wordcraft-cli/src/main.rs` | contract `export_markdown_reads_path_and_never_writes_over_it` (the `.docx` byte for byte as it was, no `OLD_` copy, its Markdown returned, `out` / `output` write the `.md`, four refused `out`s); `cmd::whiq_preview::tests::markdown_goes_to_a_file_whole_or_in_parts_of_any_size` |

Test status (Linux x86_64, debug build): `cargo test --lib` of `wordcraft-formats` (147),
`wordcraft-engine` (636) and `wordcraft-mcp` (18), `wordcraft-cli` unit tests (16) and the
contract suite (33) pass; clippy `-D warnings`, `fmt --check` and `cargo check -p wordcraft-engine
--target wasm32-unknown-unknown` pass. On the platform's Aurora Tower report the preview's list
labels are `•` (no private-use character left), the Markdown's `- ` items, and `render_page`
draws the bullets.

## Corpus gate fixes (2026-10-31): nested fields, moves, a stable Arabic fallback, embedded Latin fonts

The platform's engines corpus gate (White Hat IQ `docs/engines-corpus/README.md`, run 2026-10-31)
found these on public files; W4 and W5 are not in this pass.

| # | Change | Where | Tested by |
|---|---|---|---|
| W1 | **A field nested in another field's code stays a field.** `{ IF { PAGE } = { NUMPAGES } "last page" "" }` (the last-page footer of the Maine DOT minutes) was saved as `IF 1 = 1 "last page" ""`: the reader froze each nested field into its cached result, so Word showed the footer on every page. A nested field now stays in the outer field's `instr` with its own code, cached result, lock and dirty flag, between Unicode noncharacters (reserved for a program's own use, never in a file: `fields::NEST_BEGIN` … `NEST_END`), to any depth; the writer writes it back as a field (begin, code, separate, result, end). What shows is still the outer field's result; the code view (`{ … }`, Shift+F9), `fields.selected` and mail merge's `IF { MERGEFIELD … }` see the nesting in braces, as Word shows it (`fields::instr_code`); a table formula reads a nested field as its result (`instr_flat`). The markers are stripped from code read from a file or given to `fields.setCode`. | `crates/doc/src/fields.rs` (`nest`, `instr_parts`, `instr_code`, `instr_flat`), `crates/docx/src/read/story.rs` (`end_field`), `crates/docx/src/write/story.rs` (`code_runs`), `crates/layout/src/fields.rs` (`field_code_text`), `crates/engine/src/cmd/{fields,mailings,references}.rs` | `corpus_roundtrip::nested_fields_stay_fields_on_save` (failed before: one field written of six), the corpus document `nested-fields.docx` (two and three deep, a locked dirty nested field) in `every_corpus_document_survives_open_and_save` and the contract suite's `every_corpus_document_survives_open_and_save_through_mcp`; `fields::nest_tests` (splitting, braces, stray markers) |
| W2 | **Tracked moves stay moves.** A move range may end between a table's rows or cells (ECMA-376 §17.13.5 allows range markup there; Word ends a move that takes in a whole table after its last row). The table reader skipped those markers, so the range never closed and the whole move was saved as plain deletions and insertions (Open-XML-PowerTools' RA001: 30 move marks lost). Markers between rows and cells are now read in document order. Text deleted inside a move's source (`w:del` in `w:moveFrom`) keeps the move as well as the deletion: new `CharProps::moved_from` (the move's revision), written as `w:moveFrom` around the `w:del`, with the move range around it. | `crates/docx/src/read/story.rs` (`collect`, `read_table`, `RunCtx::moved_from`), `crates/doc/src/props.rs`, `crates/docx/src/write/story.rs` (`rev_wrappers`, `moves_of`) | `corpus_roundtrip::moves_ending_in_a_table_stay_moves_on_save` (failed before: no `move7` revision), the corpus document `tracked-move-table.docx` in both corpus tests; RA001 over MCP: 15 `w:moveFrom` and 15 `w:moveTo` kept, ranges named (its round trip still lists the tracked table-property changes, `w:tblGridChange` / `w:tblPrExChange`: W5) |
| W3 | **Arabic falls back to the same face whatever has loaded.** On Linux `export_pdf` of the 342-page Arabic `.doc` failed "page 341 does not exist" (N depending on what ran before): the document asks for Simplified Arabic part way through, whose stand-in, the installed Noto Naskh Arabic, then loaded and outranked the embedded Noto Sans Arabic for every later fallback (both are on the right-to-left preference list, Naskh first). The page count was taken from the first layout, the PDF drew a second one with Naskh from the start and fewer pages. Windows has no Noto Naskh Arabic, so it passed. An embedded face (craft-fonts' Noto Sans Arabic) now comes first for right-to-left letters it has, so the choice no longer depends on load order, and every machine draws fallback Arabic the same. Text in an Arabic font of its own (Simplified Arabic → Noto Naskh Arabic) is unchanged. Measured on the `.doc` here: `export_pdf` now writes 429 pages, the same twice in one process and after other calls (it failed on page 341 with whiq-v0.7.4). | `crates/fonts/src/fontdb.rs` (`loaded_fallback`, `fallback_order`, `FontFace::embedded`) | `word::tests::arabic_fallback_stays_the_same_when_a_system_arabic_font_loads` (failed before: Noto Naskh Arabic after the load); the `.doc` over MCP: `export_pdf` writes every page |
| W6 | **The Latin presentation fonts are embedded**, as GridCraft and DeckCraft embed them: `crates/fonts/build.rs` reads craft-fonts' `fonts/latin-manifest.txt` too (Carlito, Caladea, Liberation Sans / Serif / Mono with real italics, Inter, Lato, Montserrat, Open Sans, Roboto…, less the faces already bundled), 41 faces more (47 in all, the binary 85 → 103 MB). The default text font (Aptos, like Calibri) resolved to the host's fonts: Carlito on Linux, the system Arial on Windows, which has Arabic letters, so the platform's Arabic smoke line was set in Arial instead of the embedded Noto Sans Arabic and `engines-fetch` failed there. Aptos and Calibri now resolve to the embedded Carlito, Arial to Liberation Sans when Arial is not installed, and Arabic in them to the embedded Noto Sans Arabic. A release build (`CRAFT_FONTS_REQUIRED`) fails without Carlito, Caladea and Liberation Sans / Serif / Mono. `server_status.fonts.default` names Carlito. The release archives already carry every craft-fonts licence. | `crates/fonts/build.rs`, `crates/fonts/src/word.rs` (`resolve_in`), `crates/mcp/src/runtime.rs` (`fonts_json`) | `word::tests::office_fonts_resolve_to_embedded_faces_and_their_arabic_to_the_embedded_arabic_face` (failed before: Aptos → DejaVu Sans, the host's stand-in for Arial, drawing the Arabic); contract `arabic_paragraphs_are_right_to_left_and_exported_with_embedded_fonts` (the PDF embeds `+NotoSansArabic`, `fonts.default` is Carlito) |

Also: the round-trip diff tool counts `w:delText` / `w:delInstrText` as containers, like `w:t`
(a save that merges two runs of deleted text lost nothing; the text is compared by paragraph:
`crates/docx/src/roundtrip.rs`). Upstream test updated (marked WHIQ):
`fixtures.rs::unbalanced_fields_and_markers` pinned the nested `MERGEFIELD` frozen to its result.

Test status (Linux x86_64, release build, craft-fonts 43913056 with `CRAFT_FONTS_REQUIRED=1`):
`cargo test --release -p <crate>` for every library crate and `wordcraft-cli` passes: 2249 tests,
0 failed, 1 ignored upstream (docx 325, engine 669, layout 341, proof 203, doc 154, formats 148,
docbin 92, metafile 62, fonts 61, pdf 44, render 35, mcp 23, zotero 21, geom 8, control-key 3,
`wordcraft-cli` 27 and the contract suite 33/33); `smoke.sh` passes on the release binary;
`cargo fmt --check` passes.

## Interface labels

The six command labels the WHIQ commands add (Edit by Anchor, Change Report, Accept or Reject
Changes, Find Anchor, Import Markdown, Apply Theme) are translated in every catalog in
`crates/ui-egui/src/i18n/*.tsv` (machine-quality; native review welcome).

## Test status (Linux sandbox, no GPU)

After round 2, with `CRAFT_FONTS_DIR` (craft-fonts 8dcdacd), `WORDCRAFT_FONT_DIRS` (Noto Sans
Myanmar), `WORDCRAFT_REQUIRE_SCRIPT_FONTS=1` and `WHIQ_REAL_DOCX_DIR` (114 Apache POI Word files):
`cargo test --workspace --no-fail-fast` runs 2821 tests: 2820 pass, 2 are ignored upstream, and one
fails because this machine has no GPU: `wordcraft-ui-egui objects::tests::a_dragged_shape_leaves_the_text_behind_it`
(a wgpu adapter: "No adapter found"). `cargo build --release -p wordcraft-cli` (with
`CRAFT_FONTS_REQUIRED=1`) succeeds; the contract suite passes 20/20 and `smoke.sh` passes on the
release binary; `cargo xtask wasm` and `cargo xtask layers` pass.

After the parity pass (2026-10-18), with craft-fonts at the shared pin **43913056**
(`CRAFT_FONTS_DIR`, `CRAFT_FONTS_REQUIRED=1`), `WORDCRAFT_FONT_DIRS` (Noto Sans Myanmar) and
`WORDCRAFT_REQUIRE_SCRIPT_FONTS=1`: `cargo build --release -p wordcraft-cli` succeeds;
`cargo test --workspace --release --no-fail-fast` runs 2827 tests: 2824 pass, 2 are ignored
upstream, and the same one fails for want of a GPU (`wordcraft-ui-egui
objects::tests::a_dragged_shape_leaves_the_text_behind_it`, "No adapter found");
`real_word_files_keep_what_the_fork_keeps` passes on the Apache POI Word files (130 .docx/.docm in `test-data/document`)
(`WHIQ_REAL_DOCX_DIR`); the contract suite passes 22/22 against the release binary and against
the musl binary; `smoke.sh` passes on both.

## v0.7.6 — hosted-test finding (2026-11-01)

- **No double title from a Markdown import** — with a `title` and a body that already opens with that title (its first
  paragraph, e.g. `# Title`), `file.importMarkdown` no longer makes a cover page by default (the title showed twice: the
  cover and the heading under it). `cover: true` still makes one; a different first heading keeps the cover. Test:
  `whiq_markdown.rs` `a_body_that_opens_with_the_title_gets_no_default_cover`.

## The preview's header/footer page numbers show as fields (2026-11-02, whiq-v0.7.7)

`render_preview` draws a header/footer once per preview sheet, and a sheet is not a printed page — a footer's PAGE /
NUMPAGES fields showed their saved result, "Page 1 of 1" on every page of a pilot customer's document. In a header or
footer a page-number field now shows as "#" (Word computes it on open and print); in the body a field keeps its result.
`crates/formats/src/whiq_preview.rs`; test `page_number_fields_in_a_footer_show_as_a_field_not_the_saved_one`.

## A picture given both sides keeps its aspect ratio unless unlocked (2026-11-02, whiq-v0.7.8)

`picture.size` already locked the ratio by default for one side; given both, it set both, stretching the photo. Owner's
rule, as in PowerPoint: for a picture with the ratio locked (the default), the width wins, the height follows, and the
answer's `note` says the height asked for was not used and that `lockAspect: false` sets both freely (warning that a
large change of shape squeezes or stretches the photo). With `lockAspect: false` both apply and the note says the shape
changed. Shapes, charts and groups size as before; the app's own Size boxes send one side and are unchanged.
Test: `cmd/objects.rs` `whiq_picture_both_sides_locked_the_width_wins_and_says_so`.

## Undo the call (2026-11-06)

Owner's decision (2026-11-05): when one call fails half way, the document goes back to exactly how it was before that
call, and the error says "nothing of this call was applied" (`rolled_back: true`) — send it again, fixed. `batch` keeps
its rule (an error keeps commands 1..k-1, `failed_at`; a cancel rolls back).

- `call_tool` now takes the call's snapshot (`Backend::begin_call`) for every call, after the open slot and the
  `document` switch; `batch` and multi-paragraph `type_text` no longer take their own.
- Multi-paragraph `type_text` that fails on line k: lines 1..k-1 are taken back (`typed_paragraphs: 0`); the reason
  names the paragraph. A backend that can't roll back (a running app) keeps them and says so.
- A panic in MCP code (outside an engine command, which already catches its own): `call_tool` puts the document back,
  then the open slot, the caller's name and the active document as after any call, and passes the panic on
  (`whiq::Panicked`); the runtime auto-saves as before and answers `internal` with `rolled_back` and "nothing of this
  call was applied". An open that panics brings back the document it set aside; an open into the blank document that
  panics leaves a blank, untouched one (no file behind it, so a later save can't write it over that file).
- `compare_documents` whose change report fails takes the comparison back.
- A save that stamped the caller as the document's creator and then failed takes the stamp back.

`crates/mcp/src/whiq.rs` (`call_tool`, `type_paragraph`, `nothing_applied`, `Panicked`), `whiq_review.rs`, `lib.rs`
(`end_open`), `runtime.rs` (panic arm). Tests: `crates/mcp/src/tests.rs` (`type_text_that_fails_half_way_types_nothing`,
`a_panic_half_way_leaves_the_document_as_it_was`, `an_open_that_panics_brings_back_the_open_document`,
`an_open_into_the_blank_document_that_panics_leaves_it_blank`, `a_comparison_without_its_report_is_taken_back`,
`a_failed_save_takes_back_the_creator_it_stamped`, `a_failed_batch_command_keeps_the_ones_before_it`); contract
`a_panic_is_answered_and_the_work_auto_saved` (`__panic {text}` types first, then panics).

## Desktop-only tools are not listed headless (2026-11-27)

The platform runs the server headless, where `screenshot`, `click`, `key` and `ui_inspect` can only answer that they need the desktop app; an agent offered
them wastes a call on a refusal. `tools/list` now lists them only when the app is attached (`--connect`): hidden, not removed —
a call still answers that it needs the app, and the pictures an agent can have headless stay listed. With the app every tool is
listed as before, annotations unchanged. `crates/mcp/src/whiq.rs` (`DESKTOP_ONLY`, `listed_tools`); `server.rs` and the runtime's quick `tools/list` (`runtime.rs`, from `Shared::has_ui`, set by the CLI and `Server::new` / `with_shared`).
Test: `crates/mcp/src/tests.rs` `desktop_only_tools_are_listed_only_with_the_app` (headless every tool but the four, named in
the test; each of the four still answers `unsupported`; with an attached app every tool, the four's annotations and `caller`
checked) and `the_stdio_loop_lists_desktop_only_tools_only_with_the_app` (the same through `runtime::serve`'s quick answer). A
lock poisoned by a panic elsewhere still gives the real `has_ui` (never a default).

## Item 26: no limit of ours the caller is not told about (2026-11-28)

The platform's ledger item 26 (the owner's nine rules for the limits inside the engines we own, 2026-11-28), as GridCraft's
(its WHIQ-CHANGES, "Item 26"). Every row of the inventory (`docs/item26-inventory/wordcraft.md` in the platform) is now refused in
words, said in the answer, marked `AGREED LIMIT (owner, 2026-11-28)` with its reason, or removed. This replaces rows 4 and 196 of
the tables above: there is no `--max-result-bytes` / `max_bytes` any more, and arguments are no longer converted.

- **One answer rule** (rule 2) — `crates/mcp/src/answer_cap.rs` (the platform's rule, as GridCraft's): over 131,072 characters an
  answer is cut by structure and saved whole in the write root (`result_truncated`); a reading tool pages by size with
  `continue_from`, and a page that still does not fit (one item larger than the rule) is cut the same way; the text block is
  the compact JSON (pretty, it was larger than what the rule measured). A Markdown part answered (not written to `out`) holds at
  most 114,688 characters — a larger `part_size` is refused; render_page's pictures (16 MiB) travel as image blocks.
- **Lists** (rule 3) — a tool that changes the document shows 25 of each list with `<list>_total` / `<list>_note` naming the
  file; reading tools return what is asked (every formatting run of a paragraph, every accessibility issue — past 50 and 500
  they were left out).
- **Wrong input refused in words** (rule 1) — an argument of another type ("2", "yes", "a, b", a number as text) says what was
  sent and what is taken ("send it without quotes"); `async` is true or false; part, section, page or occurrence 0, a preview
  part under 200 characters, a picture budget over 1 GiB, a minScore, scale, copies, heading or contents level or theme size
  outside its range, an author name over 255 characters, an unknown template, and a save of a never-saved document without
  `path` (it answered success and wrote nothing) are refused. The CLI's flags refuse values outside what works.
- **Faults fixed** — finished jobs were dropped by the key's text (job-10 before job-2); recovered files past 500 / 50 were left
  out of the lists and the 1,000th of one name replaced the last; OLD_ copies stopped at 999; an engine message reached the agent
  as its first line only; a file refused for permission was told to retry in 5 s; the stale-spill sweep took an age it never used.
- **Thresholds visible** (rule 7) — compare_documents says how many paragraphs it compared word by word (over 2,000 characters)
  and how many stretches as one block (over 4,000 words); a removed note cut to 1,000 characters ends with "…".
- **Timers, memory, necessary and desktop limits marked** (rules 5, 6, 8); server_status says the memory budget and where it
  comes from.

Tests: `tests/mcp-contract` (the answer rule pages 3,000 paragraphs, each answer within it; a part over the rule refused, the
whole document to a file; wrong types refused), `crates/mcp/src/contract.rs` `arguments_are_forgiving` (what is still taken and
what is refused).

### Item 26, from DeckCraft's blind review (2026-11-28)

The same faults looked for here: the warnings and the renamed files added after the answer rule, the status and every error are now
held to the rules too (25 of a long list with its total and the file; the answer within 131,072 characters, cut by structure and
saved whole).


### Item 29.3 (2026-11-29)

A cut answer is saved whole in the write root, as written above: the whole copy of every answer cut at the end (a preview or Markdown part over the rule, an error, a long warnings list) went to the system's temp folder, where
neither the platform (it reads a cut answer from the engine's write root only) nor an agent could reach it. Contract test:
`a_cut_answer_is_saved_whole_in_the_write_root`.

A call's heartbeat (the progress note sent when no step is counted) comes first a second after the call began, not at once, and no
note is sent in the turn the call's answer is written: a heartbeat at 0 s went out with a quick call's answer, and the MCP client,
which reads notes after answers, logged it as a progress of a call it no longer knew ("Received a progress notification for an
unknown token"). Contract test: `a_quick_call_gets_no_progress_with_its_answer`. A note for a counted step is still sent when the step is done, so one sent just before an answer can still be logged that way;
the platform reads such a note as the engine being alive (its liveness check, craftSupervisor.ts).

## Item 29.8: seventeen tools, every other action a command (2026-11-30)

The owner's tests on the tools (White Hat IQ ledger item 29.8, `docs/ITEM29-OFFICE-CRAFT-TOOLS.md` in the platform): 31 tools became 17
for the agent — `list_commands`, `execute`, `batch`, `new`, `open`, `save`, `close`, `import_markdown`, `inspect`, `export_markdown`,
`render`, `review_edit`, `changes`, `compare_documents`, `server_status`, `job_status`, `cancel` — and two for the platform, marked
`_meta["whiq/audience"] = "platform"`: `render_preview` and `evict`. `screenshot`, `click`, `key`, `ui_inspect` are listed with the
desktop app only, as before.

- **Names.** `new_document`, `open_document`, `save_document`, `close_document`, `inspect_document`, `render_page` are `new`, `open`,
  `save`, `close`, `inspect`, `render`. Errors, job records and notes name them so; no old name is kept (the short aliases left are
  `status`, `job(s)`, `stop`, `commands`, `run`, `load`, `openfile`, `saveas`, `savefile`).
- **save** writes a PDF of every page or `pages`, with or without `markup`, as `export_pdf` did (the document stays on its file).
  **new** also starts from a template file (`path`: .dotx, .dotm, .docx), which `file.newFromTemplate` did.
- **changes** `{action: list (default) | accept | reject, ids, author, kind, all}` is list_changes, accept_changes, reject_changes.
  **review_edit** `check: true` is find_anchor: each operation's anchor is found (where, how it matched, the closest phrases) and
  nothing is changed.
- **Removed, the command does it**: type_text `text.insert` (the text typed literally, `raw`, as the tool typed it; `paragraphs: true`
  each line a paragraph, its direction from its first letter; a failure takes the paragraphs back in `execute`, keeps them in a batch
  as the commands before it are kept), select_text `select.text` (occurrence 0 or a count sent as text refused, the same text in
  another case selected and said, the closest phrases when it is not there), get_text `document.text`, export_text
  `document.textToFile` (and `export_markdown` with `markup: false`, `out`), apply_theme `styles.applyTheme`. A parameter these two
  routed commands do not read is said in `warnings`. `parity` is the CLI's (`wordcraft-cli parity`); `list_jobs` is `job_status`
  without a job_id; `roundtrip_check` is `open`'s.
- **Lifecycle.** `file.open`, `file.new`, `file.newFromTemplate`, `file.importMarkdown`, `file.save`, `file.saveAs`, `file.close` are
  refused by `execute` and in a batch, naming the tool that does it (the tools give and check the `document` handle).
- **A call that only reads pages a long answer by size** (`continue_from`), as the read tools did: a command the engine marks as
  changing nothing, `changes` with action list, `review_edit` with `check: true` — not the list rule of a call that changes something
  (25 shown, the rest in a file).
- **The files a command reads**: `execute` and `batch` carry `_meta["whiq/files"].commands` — the commands that read a file the call
  names and the params naming it (`insert.picture`, `insert.textFromFile`, `styles.organizer`, `styles.copyFrom`, `review.compare`:
  `path`), so a supervisor stages those files as it stages a tool's `read` arguments. The contract test checks the list and that each
  is a command.
- **`execute` and `batch` say what they do**, as GridCraft's and DeckCraft's do: every action is a command (list_commands finds them),
  a command that changes nothing pages its answer, the lifecycle is the tools; a batch stops at the first error keeping what ran
  before it (`failed_at`, `results`), keepGoing runs the rest, a cancel undoes the whole batch. (The upstream lines said only "run one
  command" and "stops at the first error unless keepGoing".)
- **list_commands shows what a route reads**: text.insert's summary says `paragraphs` (each line its own paragraph, as the tool
  type_text typed) and `raw` (default true; false applies AutoFormat and AutoCorrect as typing would) — the route read them, the list
  did not say so (found by the argument map of item 29.8).
- **`documents_touched`** on every answer that opened, closed, saved or changed a document: `{opened: [{document, path}], closed, saved: [{document,
  path}], changed}`, from each document's identity, revision and save count before and after the call (the session counts saves to
  the document's own file: `Session::saves`). A save's path is the full path. The platform tracks documents from it.
  An opened document carries its file (`{document, path}`: none for a new or imported one). A close does not name as opened the
  blank document Word keeps in the closed one's place: a supervisor sees the engine hold nothing and may close it.
- **Found by the blind review of item 29.8, fixed:**
  - `documents_touched.active`: the document active after the call, when the call changed which one is. A close that leaves another
    of the caller's documents active says it; the blank Word keeps in place of the last one is said neither as opened nor as active.
  - An error answer carries `documents_touched` too (a batch's commands before the failure stay done).
  - `_meta["whiq/reads_when"]`: execute and batch with document.text (the command of get_text), changes with no action or `list`,
    review_edit with `check: true`. The platform lets a planning chat and its read-only advisor make these calls. A command's answer
    pages by size only for these: the engine's `mutates: false` is also on edit.undo, styles.apply, file.saveAs and others that
    change the document or write a file, which a call again would repeat.
  - The `commands` file map lists the files more commands read: review.compare and review.combine (`path`, `original`),
    styles.applyTheme (`theme.logo`), font.add, mailings.recipients, insert.object, tools.attachTemplate, tools.updateStyles,
    picture.change.
  - file.saveTemplate is the tool `save` (refused in execute and batch, as the other lifecycle commands are).
  - The `jobs` alias of job_status is gone; the descriptions and instructions no longer offer `async` (the platform hides it).
- **`would_drop`** (owner, D2 A): `open` of a .docx, .docm, .dotx or .dotm says what a save would drop and how to proceed; nothing
  when nothing would. The check reads as not lost what the save writes otherwise and loses nothing by: a part with nothing in it
  (comments with no comment, custom properties with no property, relationships with no relationship) with the relationship to it,
  the note marks of the footnote and endnote separator lines, a line feed inside a text element (Word shows it as a space), a table
  row marked "not a header row". Measured on 9 real Word files: all open with nothing to drop. A part nothing refers to is still
  reported.
- **Instructions** name the tools, the common commands and the two new answers; the "pass caller" sentence is gone (the platform
  sets it).
- Tests: `tests::seventeen_tools_and_what_each_answer_says`, `wordcraft-docx tests/roundtrip_benign.rs`; every earlier test rewritten
  to the tools and commands above, its assertions kept (the roots tests fence `open` and `new` from a template through the tools).

## Item 29.8.4: every Word type it opens named (2026-12-01)

- `open` names every Word type it opens: .docx, the macro-enabled .docm, the templates .dotx and .dotm, and Word 97-2003 .doc (it
  named .docx and .doc only, though .docm, .dotx and .dotm opened and saved, so an agent could take a .docm for a file it cannot
  edit). The platform now sends each of these to WordCraft to read and preview.

## Item 30: upstream fixes taken, and faults of ours fixed (2026-12-04)

- Upstream picks: a malformed main part is reported (8a3d7bc7); an automation save checks the directory entry it replaces, not only a
  link's target (75ea3e24, its test moved to this fork's tool names); Arabic letter numbering (b032cfa3); brackets of right-to-left list
  labels (17b3119e, onto this fork's shaper); mixed-direction runs saved with their direction (36a58266); every VML shape and a group's
  members (25439af8), signature lines (2e9a78c7); equations at paragraph level (e6b03a2c); tracked style changes w:stylePrChange (ef097cb0).
- Arabic letters join across a change of formatting or a tracked insertion (upstream #4093, ported by hand onto this fork's shaper:
  `ShapeContext`, `shape_in`, `joins_cursively`, the layout's `shape_around`).
- A damaged main part opens with what comes before the damage, and `open` says so (`damaged`, a next step to tell the user and keep the
  original) — the owner's answer: warn, not refuse.
- A VML picture the reader cannot show is kept as it was written (it was lost on save), except a header's watermark, which the document
  writes again from its own setting (not kept twice); the hostile-shape test now expects the picture kept, never drawn.
- The round-trip check (`open`'s `would_drop`): tracked changes in styles.xml and numbering.xml are compared; a legacy VML picture or
  shape written back as DrawingML is not listed as lost (every `w:pict` that went matched by a `w:drawing` that came: said as benign).
- Release: the fonts come from this fork's `craft-fonts` branch (storytold/craft-fonts 4391305, tree 93881ff, checked at build).
- Tests: docx fixtures (VML, watermark), `a_legacy_vml_shape_written_as_drawingml_is_not_a_loss`, the joining tests, automation_roots.
- Blind review fixes: a `w:pict` with any shape or group member the reader cannot show (a polyline, WordArt, a member past the group
  depth or count) is kept whole as written, not drawn in part; only the document's watermark is taken from a header (another
  section's different one is kept); the round-trip check counts as rewritten only what the reader maps from VML (shapes' size,
  colours, image, text box, arrows, wrap: `vml_mapped`), so a shadow, a crop, a gradient or a fill's transparency is still a loss;
  shape types are not compared element by element and `o:spid` (Word assigns it again) is noise; a kept run keeps its `w:rPr` and its
  `w:ins`/`w:del`; resolving changes by id no longer resolves the style definitions' changes with the first paragraph's (a style's
  change resolves by its own id, and the report names the style); a syntax error (a bare `&`, a comment left open) opens what comes
  before it instead of being refused as a missing file, and damage before the text starts is refused as damage; the round-trip check
  says a part it could not compare (`not_compared`); `open` reads the file once and joins its next steps; the joining port borrows the
  shown text instead of copying it per run.

## Item 63.3 (2026-12-09): `import_markdown` removed — a report is written the Word way

- **`import_markdown` / engine command `file.importMarkdown` removed** (owner, 2026-12-09, White Hat IQ ledger item 63.3: "remove
  all 3 'build' tools from each engine"; on this one: "isn't the engine's job creating the native document type, and now you're
  treating word documents as markdown that get transformed into docx?"). A report is written as in Word — `new` (or `open` on the
  company template), typed with the document's own styles in a `batch` (`text.insert`, `insert.pageBreak`, `insert.table`,
  `insert.picture`, `insert.header` / `insert.footer`), then `save` (a `.pdf` path writes a PDF). A `.md` the user has is opened
  with `open` (the CommonMark / GFM reader: headings as Heading 1–6, emphasis, tables). `styles.applyTheme` stays, moved from
  `whiq_markdown.rs` to `whiq_theme.rs`. The contract tests that made documents with it make them with `new` / `open` and the
  commands; `markdown_imports_the_platforms_document_shapes_with_a_theme` and `blocks_import_user_text_verbatim` went with the
  tool; `a_theme_restyles_the_open_document` keeps the theme's test. Tool list: `tests::sixteen_tools_and_what_each_answer_says`.
- **Typing after a new table of contents goes on after it** (fault found 2026-12-09 writing a report the Word way): Insert ▸ Table of
  Contents left the insertion point at the table's start, so the next words typed went in front of the contents. As in Word, the
  insertion point now goes on in the paragraph after the table. Test: `tests::typing_after_a_new_table_of_contents_goes_after_it`.

## Item 63 review (2026-12-09): replacing the contents keeps the insertion point; import_markdown's last words

- **references.toc with settings over an existing table of contents** leaves the insertion point where it was, moved with the text,
  as Word does (it was put at the table's start); one that was inside the old table goes on after the new one. Test:
  `replacing_the_contents_leaves_the_insertion_point_where_it_was`.
- The `cancel` tool's description no longer names a Markdown import; a stale comment fixed.

## Item 64 (2026-12-10): review the Word way; names and params as listed, others refused in words

- **`review_edit`, `changes` and `compare_documents` removed as tools; `review.edit` and `review.find` removed as commands**
  (findings A1, B1, B2; owner 2026-12-10, on condition nothing is lost). A reviewer works as in Word: `review.trackChanges`,
  `select.text` (or `edit.find`), then `text.insert` / `text.delete` / `review.newComment` / `para.style` / table commands, in one
  `batch`; `review.changeReport` and `review.resolve` report and accept or reject by id, author, kind or all; `review.compare`
  compares two files. What review.edit had that the commands lacked moved to them: **`select.text`** takes `fuzzy: true` (also a
  match ignoring case, quote, dash and space differences, then the closest phrase scoring at least `minScore`, 0.3–1, default
  0.8) and `matchCase: false`; the answer's `match` says how it matched (exact | case | normalized | fuzzy, score, found); not found
  is refused with the closest phrases and nothing selected. With no `story`, `select.text` looks in the caret's story and then the
  main text, as Word's Find goes on into the main document (from a footnote or a header, body text was "not found"). A batch stops
  between commands when cancelled (review.edit's safe points between operations).
- The owner's checklist (the table above, 2026-10-30) is done the Word way: `an_agent_works_a_word_document_like_a_person_in_word`
  creates the heading above the list (`caret.home`, `text.newParagraph`, `para.numbering {off}`, `para.style`), comments, tracked
  and untracked Replace All, " and dry" typed after the words, the table row added (`table.insertRowBelow`, `text.tab`) and a cell
  typed over, accepts and rejects by id, deletes a paragraph (`select.paragraph`, `text.delete`), a row (`table.deleteRow`), a
  picture (`select.range` on it, `text.delete`), a comment (`review.deleteComment {id}`) and a section break (Backspace at the
  start of the next section); `hundreds_of_edits_go_in_one_call` does review_edit's 300 operations as one batch of commands (rows
  added by Tab in the last cell).
- **Faults found and fixed**: joining two paragraphs across a section break kept the break (`Paragraph::append` takes the joined
  paragraph's section: the break goes, tracked or not — `joining_across_a_section_break_deletes_the_break_tracked_or_not`);
  rejecting a style's change with `review.resolve` while Track Changes was on recorded the rejection as a new change (resolve is
  not the author's formatting: `fmt_revisions::records`). A row inserted with Track Changes on is not tracked as an inserted row
  (its typed text is) — the same before and after; a gap against Word (a row's own `w:ins` is not modelled), the platform's ledger item 66.
- **64.1, a param a command's doc does not name is refused** (it was a warning and the command ran without it), naming the params
  the command takes. **Rule A (owner, 2026-11-28), names as listed**: tool aliases, command ids in another spelling (the server
  guessed them), argument synonyms and `background` (an older name of `async`) are refused with the closest names.
- Readers: `crates/mcp` and `tests/mcp-contract` rewritten on the commands; `smoke.sh` expects `FORMAT_BOLD` refused with
  `format.bold` closest (its fonts check needs `CRAFT_FONTS_DIR`, as before).
- **Found by item 64's before / after test, fixed.**
  - `review.compare` compared a changed table as one block: one changed word in a clause table marked the whole table deleted and
    inserted again (27 and 27 changes for two edits in the contract test). A changed table that pairs with a table of the same rows
    and cells is now compared cell by cell, as Word's Compare does (`diff_blocks`, recursive into cells).
  - `review.compare` dropped the revised document's comments (their anchors came over with the text, the comments did not: an empty
    comment, or none). They now come into the result with their text and replies, as Word's Compare brings them (its Comments
    option, on by default; `comments: false` leaves them out). The parameters listed as "accepted; not honoured yet" (moves,
    headersFooters, footnotes, textBoxes, fields) are no longer listed: a parameter not read is refused in words (rule A).
  - `select.text` answered only where the selection is; an agent checked each selection with a second call before typing over it.
    It now says what it selected, as its near match does: `match: {found, kind: "exact", score: 1, occurrence}`.
  - The export's `stats.insertions` / `deletions` counted revisions, and one revision can mark several stretches (a compare marks
    every change with one; an earlier file may share one): five changes read as one insertion and one deletion. They now count each
    marked stretch, as review.changeReport lists them.
  - The instructions give a review in one batch (track changes, select, type over, delete, comment).
  - Tests: `compare_goes_into_a_changed_table_by_cell_and_brings_the_revised_comments`, `select_text_says_what_it_selected`,
    `tracked_changes_are_marked_with_author_and_date` (one revision over two stretches counts two).
  - A selection inside one paragraph (select.range, select.word / sentence / paragraph) answers its `text` too, so a selection is
    checked without document.selection. Test: `select_text_says_what_it_selected`.
- **Item 64's blind review, fixed.**
  - About 70 commands read parameters their description did not name, so the strict check refused them (`view.ruler {value}`, the
    `format.*` toggles, `select.collapse {end}`, `review.resolveComment {id, value}`, `table.borderPainter {kind, width, color}`…).
    Each description now names what its command reads; the description parser also reads `"k"? (what it is)`.
  - Synonyms went (rule A, exact names): `readAloud.speed` `rate` (it is `value`), `chart.legend` `position` (`pos`),
    `chart.dataLabels` `value` (`on`), `wordArt.textFill` `color` (`fill`), SmartArt's `colors` / `variant` read each other's name.
    `styles.applyTheme` reads `theme` by its own names only (the flat, snake and camel spellings and a theme at the top level were
    import_markdown's); a name the theme does not have or a colour it cannot read is refused, named.
  - `insert.equation`, `equation.insertStructure` and `equation.set` take one of `id`, `builtin`, `latex`, `linear` (each now
    listed); more than one is refused (the first was taken). `para.outlineLevel` above 9 is refused (it was taken as 9).
  - `select.text` reads the text as Word's Find does: tracked deletions and objects left out, in every story, occurrences counted so
    (a deleted word was selected); `minScore` without `fuzzy` is refused. A selection's `text` leaves deleted text out, and a whole
    paragraph (which ends where the next starts) answers its text.
  - The MCP no longer selects the same text in another case unasked (it did, its match saying "exact"): the refusal names
    `matchCase: false` (the engine's own case-blind match, which says `kind: "case"`) and `fuzzy: true`.
  - `review.compare` / `review.combine` carry both documents' comment anchors through a changed paragraph and keep the original's on
    a paragraph the same (they were lost); with `comments: false` no revised anchor comes. No depth of 16 of its own (the file's 256
    levels of XML bound a table's nesting). Shown in a new document (`showIn` revised / new, or an `original` given), the comparison
    is a new document with its own handle and the open one stays as it was (it was replaced, unsaved work and all).
  - Tests: `select_text_reads_the_text_as_shown`, `compare_keeps_the_comment_anchors_of_both_documents`,
    `a_theme_sets_the_fonts_and_colours_as_one_style_batch` (refusals), MCP
    `parameters_by_their_names_and_a_comparison_beside_the_open_document`; contract tests updated.
  - `overwrite` is an argument of the tools that write a file (save, export_markdown, execute, batch — in their schemas), refused on
    any other with "this tool writes no file" (it was a common argument every tool took and most ignored). Test:
    `overwrite_only_where_a_tool_writes`.
- **Item 64.3 and 64.4 (owner, 2026-12-10).** list_commands takes `query`, `offset`, `limit` (and `continue_from`) and answers
  {items, total, offset}, as the five engines now do. A batch whose command fails is undone whole (the document as it was before
  the call), as GridCraft's is, unless keepGoing — a review sent as one batch lands whole or not at all, as review_edit did. Tests:
  `a_failed_batch_command_undoes_the_batch`, the contract's list_commands paging.

## Item 66 (2026-12-11): table rows tracked as rows

With Track Changes on, a table row inserted or deleted is marked as a row (`w:trPr/w:ins|del`), listed once in the change list,
accepted or rejected per row, tinted with markup and left out of the final text. Deleting columns or cells, merging and splitting
are refused in words while tracking is on (Word does not track them). See the platform's ledger, item 66.

## Item 67 (2026-12-11): what the agent sends is taken, or refused in words — Word's ranges

- A parameter sent as another type stops the command where it is read, before it acts, refused naming its path; whatever it set
  meanwhile (Find's options, the view, customizations) is put back. Before, it was read as absent and the default ran silently.
- Numbers are checked against Word's own ranges (`cmd/word_limits.rs`, each marked AGREED LIMIT) and refused in words outside
  them, whole formatting objects (`format.set`, `para.set`, `styles.modify`) included; text is no longer cut. Numbers of our own
  were put to the owner (67.6): kept and marked, or removed.
- Faults fixed beside it: a built-in table style the file lacks is added on first use (it was refused, so `insert.spreadsheet`
  failed on files from other producers) and an unknown one is refused naming those there are; Word's exact (negative) top and
  bottom margins and its crop outward are kept and drawn; the app's numeric fields no longer change a value lying outside their
  range when drawn, and take Word's ranges in the unit shown.

## Item 70 (2026-12-11): a `.doc`'s tracked changes are read; the review commands cover every story

- The `.doc` reader reads tracked insertions and deletions of text, paragraph marks and table rows (`sprmCFRMarkIns` / `Del`, also
  as a piece's Prm0), with their authors (`SttbfRMark`, UTF-16) and dates (DTTM; a date that does not exist reads as no date, as a
  `.docx` change without `w:date`). One revision per run of neighbouring characters by the same author at the same time, only
  characters that reach the document counted (a comment reference or a field's own characters no longer split one); each tracked
  row a revision of its own. A revision's author name counts against the reader's text budget (a hostile file repeating a long
  name was read into gigabytes), and the budget's refusal gives exact figures. Formatting changes in a `.doc` are not read
  (platform ledger item 73).
- `review.changeReport` / `review.resolve`, Next / Previous Change and the comment list cover every story in the order of Word's
  Reviewing Pane (main text and comments, headers and footers as Word names them, text boxes, footnotes and endnotes in the order
  the text refers to them). Text inserted by one author and deleted by another is two changes; one revision over runs of different
  formatting is one change, and a comment's or bookmark's ends inside it do not split it; a change of the list numbering alone is
  listed. Resolving by id, author or kind resolves exactly those changes, read from the text as it was before any of them, a
  paragraph's text before its mark; one call with `all` gives exactly what Accept All / Reject All give, moves included (a moved
  paragraph left empty goes whole). Next / Previous Change go through every place in the list, changes inside a larger one
  included, and say so when there is none. Identical changes (same kind, author, date and text) are told apart by their order,
  so resolving one renumbers those after it: `review.resolve` says so.
- The views without markup (`document.preview` / `document.markdown` with `markup: false`) show the document with every change
  accepted, as Word's No Markup does.
- Faults fixed beside it: every bookmark of a `.doc` is read (its end table was read with the wrong element size, so the last
  third of the bookmarks were lost), each with its own end (nested bookmarks got each other's), and names over 40 characters or
  outside the BMP whole; an unmarked cap of 10,000 notes or bookmarks, which dropped all of them silently, removed.

## Item 71 (2026-12-12): the built-in table styles are Word's

WordCraft's built-in table styles were 13 of its own ("Grid Table 4 – Blue", id GridTable4AccentBlue …), which Word did not know.
They are now Word's: Normal Table, Table Grid, Plain Table 1, Grid Table 1 Light, and Grid Table 4 and List Table 3 in Accents 1–4
(GridTable4-Accent1 …, "Grid Table 4 Accent 1" …), each with Word's own definition (borders, header and total rows, first and
last columns, bands and corner cells, from the definitions Word writes) and coloured from the document's theme with Word's tints
and shades (on the HSL lightness, rounded down, as Word's values are; the .docx reader's theme tints use the same arithmetic now,
they were one step off). Design › Themes recolours the built-in table styles a document holds as built; a Style Set leaves table
styles alone. Table Grid is based on Normal Table, and Normal Table carries Word's 5.4 pt side cell margins, as Word's. Drawing:
the left/right edges a header, band or corner cell sets between inner cells are kept (they were lost), and an edge two cells
share is drawn once, by Word's conflict rule (both were drawn). The old names' translations are gone. Also: the change report's 40 characters of context marked as agreed
(item 70.7).

## Item 72 (2026-12-12): Picture Border and Compress Pictures, Word's way

- **Picture Border** is Word's outline round the picture (DrawingML's `a:ln` on the picture, centred on its edge); the picture's
  pixels are not touched (it painted a 1–200 px frame into them). `picture.border {color?: RRGGBB | null, width?: pt}` takes Word's
  0–1584 pt weight; a colour on a picture with no outline gets Word's 0.75 pt, said in the answer; null is No Outline; a weight
  alone keeps the colour, and with no outline is refused in words. Word keeps room for the outline's outer half (the effect
  extent), and so does WordCraft. Reset Picture discards the border, as Word's does. An embedded object's picture is refused:
  it is saved as the object wrote it. The ribbon's Picture Border is Word's (No Outline, colours, Weight).
- Read and drawn: a Word document's picture borders were dropped on open (`a:ln` on `pic:spPr`, a theme colour included; a VML
  picture's when it says it is stroked; a `.doc` picture's line, or its PICF borders, the heaviest side when they differ). They
  are drawn in pages, PDF and pictures, shown in the agent's preview, and carried into a Word 2003 XML file as the picture's VML
  stroke. Word 97's borders set per side become one line, the heaviest side.
- **Compress Pictures** is Word's: `picture.compress {ppi?: 330|220|150|96|"highFidelity", deleteCropped?: bool, all?: bool}`
  resamples each picture to that resolution for the size it is shown at (in a group, as the group stretches it), never enlarges
  it, and deletes cropped-away areas unless told not to (a side cropped outward stays). No ppi: the document's default
  resolution (`w14:defaultImageDpi`), Word's 220 ppi when it names none. A photo stays a JPEG; the rest is saved as PNG (it made
  every picture a PNG, a photo bigger than before). Each picture left as it was is listed with the reason. It shrank the longest
  side to a pixel count (32–20,000).
- Faults fixed beside it: an outline wider than 100 pt was cut to 100 pt when read or saved, and to 200 pt when drawn, without a
  word (shapes, canvases and SmartArt too); Word's 1584 pt is the limit everywhere. `shape.outline` with a width alone removed
  the outline; it keeps the colour now. A picture command on a picture over 80 million pixels decoded it before refusing; the size
  is read first, and the refusal says what to do (the limit is marked as agreed).
- Blind review (item 72): saving a Word document whose drawings were not edited keeps each picture's and shape's fill and
  outline exactly as Word wrote them — theme colours, gradient lines, dashes (the save put the model's solid colour over them:
  pictures since this item, shapes before it). The HTML, ODT and RTF exports write a picture's border, and their readers read
  it (CSS outline/border, the frame's `fo:border`, the picture's `fLine`/`lineColor`/`lineWidth`). Word's Borders and Shading
  on a VML picture (`w10:bordertop` …) is read. Compress Pictures reads High fidelity as Word writes it (32767), gives the true
  reason for each picture it leaves (deleteCropped false, a crop that leaves nothing shown) and says when the pictures grew.
  `picture.style` refuses a missing or unknown style in words (it painted a white frame); a colour of null with a width is
  refused (the width was dropped). The ribbon's Weight is offered only for an outline the object has (it sent black), and
  Picture Format › Adjust has Word's Compress Pictures dialog. The preview's shape outlines and chart lines are no longer cut at
  20 pt.

## Item 74 (2026-12-12): Word's formatting of a picture or shape survives WordCraft's edits

Editing a drawing from a Word document — resizing, moving, cropping, compressing it, or changing its border's colour or weight —
wrote it back from WordCraft's model alone, so whatever Word formatting the model does not hold was lost: a rounded or oval picture,
a cloud or a 10-point star (saved as an ellipse or a 5-point star), a theme-coloured or gradient fill or line, dashes, joins, line
ends and compound lines, shadows, reflections, glows, soft edges, bevels and 3-D. A drawing now keeps those parts as Word wrote them
(`Float::kept`, `DrawingKeep`): they are written back whole while the model's view of them is unchanged, and when it changes, only
what changed is the model's (a new border colour keeps its dashes; a new shadow keeps the reflection). A drawing WordCraft wrote
keeps nothing extra. Command answers leave this Word XML out. Word's 28-style Picture Styles gallery, effect commands and drawing
a picture's effects were weighed and not built (platform docs/REJECTED-DECISIONS.md, item 74).
Blind review (item 74): a line whose colour and weight came from the shape's style is completed with the model's when edited
(WordCraft does not write the style); Group and Ungroup keep each member's own Word formatting; parts pointing at other parts of
the file (a picture fill) are not kept; Change Shape takes the new kind's geometry; Reset Picture discards Word's picture style;
a recoloured line keeps its arrowheads' type and size, a line given only a new weight keeps Word's colour, and each effect stays
Word's while unchanged; the .wordcraft JSON keeps everything kept; kept XML is written only when well-formed and of the right
kind; a colour picked makes a gradient or theme-coloured fill or line that solid colour.

## Item 68 (2026-12-12): a web page's table comes in as Word takes it

The door for a table that is already in another file (a schedule report, a spreadsheet range): Word's own Insert Text from File
with a web page, as Office moves a table between its apps as HTML.

- **The page's stylesheet applies** (`crates/formats/src/html.rs`): the rules of its `<style>` elements before an element's own
  `style` — type, class, id and universal selectors, descendant and child combinators, the more specific over the less, the later
  over the earlier. A rule the reader cannot judge (an attribute selector, a pseudo-class, a sibling combinator) is not applied, nor
  the rules inside an @-block (`@media`, `@page`). A background from the stylesheet shades a table, row, cell or run, never the page
  or a paragraph's every word. The `font` shorthand is read (what it leaves out is normal, as in CSS).
- **A cell's own borders** (`border`, `border-top` …: width, style, colour) become the Word cell's borders.
- **Column widths** from `<col width=… style="width:…">` (with `span`), else from the first row's cells; a table that gives none
  fits its contents: the widths AutoFit Contents gives are stored when the file is read (`io::fit_automatic_tables`, also on Paste,
  against the destination's text width).
- Insert Text from File (and Insert Object) given a workbook, a presentation or a PDF is refused saying what to bring instead (it
  answered "not a Word document: root element is …:workbook").
- The style reader stopped after 64 declarations and the tag reader kept 64 attributes, without a word: gone. A `rowspan` goes to
  Word's 32,767 rows (it stopped at 1,000).
- Only WordCraft's own recovered files (`.docx`, `.docm`) are listed; another engine's in the same folder was offered as this
  server's unsaved work.
- The MCP instructions said an unknown argument "is ignored with a warnings entry": it is refused (item 64).
- **Paste's sizes are the memory budget** (`cmd/paste.rs`, `ui-egui/src/system_clipboard.rs`): the fixed 16 MB for a clipboard's
  text, HTML or RTF and 96 MB for a picture, which no one agreed, are gone. A payload over this process's memory budget is said: with
  text beside it, the text (or the RTF) is pasted and a note says why the HTML was not read; with nothing else, it is refused in words
  (it said "the clipboard is empty"); Paste Special refuses it naming the field. A picture stays within the agreed 200 MB.
- **A Windows clipboard's whole page is read** (`html_fragment`): the `StartHTML`..`EndHTML` part, not the fragment alone, which
  dropped the page's stylesheet and, for a copy of cells, the `<table>` around the rows.

Review fixes (blind review, item 68):
- CSS as browsers match it: a table's rows sit in an implied `<tbody>` (`table > tr > td` does not match), `!important` wins over
  later rules, quoted values and `;` inside them are read whole, an at-rule without a block (`@import …;`) is skipped.
- A cell's own border is that cell's (Word draws only the cells that have one): it no longer turned on a grid over the whole table.
  The HTML writer puts `border="1"` on a bordered table so its own page reopens with its grid.
- AutoFit fits a table in a cell within that cell (the inner tables first, then the outer one, then each inner one again within its
  cell's room), and shares a table's stated width (`width` / `width="50%"`) over its columns by what each holds.
- Rows: a `rowspan` past the rows left is clipped to them; a merge is built on HTML's table model (an active span per column), so a
  1,500-row merge no longer took quadratic time; `bgcolor` on a row, table or row group shades its cells.
- Insert Text from File refuses by extension only a file that is there (a missing one is said to be missing) and knows more of
  Office's names (.ppsx, .ppsm, .pps, .potm, .pot, .key, .xlt, .xlam, .numbers).

## Item 78 (2026-12-14): faults the platform's test agents found

- `styles.applyTheme` colours the header row of every table whose style options show one (Table Design › Header Row) or that repeats
  one, nested tables too, and says how many tables (`table header colours (N tables)`); with none, `notes` says so. It answered
  "table header colours" whenever a colour was given, and coloured only rows repeated as header rows, so it changed nothing.
- A file that sets no font is laid out in Word's, Times New Roman (`styles::FALLBACK_FONT`, the layout's fallback; nothing is written
  into the file for it, so an unedited file stays as it was); one with no styles at all has Word's 10 pt with no spacing; an RTF with no
  font table likewise. It was laid out in our new documents' Aptos, a sans, where Word and LibreOffice show a serif.
- (review) The theme's header colours go to the rows a table repeats as header rows, else to the first row of a table whose style
  formats a header row with Table Design › Header Row on (a layout table, whose style shows none, is left alone); every repeated
  header row; a header text colour alone colours the text and leaves the fill (it did nothing).
- A batch names a failed or cancelled command by its index, as `failed_at` and `stopped_at` give it (`commands[8]`); it said
  "command 9" for failed_at 8.
- A save over an existing file says the rename once: `previous_files_renamed` and one `notice` (a warning said it a third time).
