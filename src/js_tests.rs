use std::fs;
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;

use crate::app::{
    test_write_active_input_js, TEST_CHECK_ACTIVE_EDITABLE_JS, TEST_READ_ACTIVE_INPUT_JS,
};
use crate::engine::client::BOOTSTRAP_HOOKS_JS;
use crate::hints;
use crate::ui::reader::{self, ExtractedArticle, ReaderScrollPos};

const TRICKY_INPUTS: &[&str] = &["", "hello", "a'b\"c\\d\ne</script>日本語`${foo}`"];

fn parse_js(src: &str) -> Result<(), String> {
    let allocator = Allocator::default();
    let source_type = SourceType::cjs();
    let ret = Parser::new(&allocator, src, source_type).parse();
    if !ret.diagnostics.is_empty() {
        let msgs: Vec<String> = ret.diagnostics.iter().map(|e| e.to_string()).collect();
        return Err(msgs.join("; "));
    }
    Ok(())
}

fn assert_valid_js(label: &str, src: &str) {
    if let Err(err) = parse_js(src) {
        panic!("invalid JavaScript in {label}: {err}");
    }
}

#[test]
fn parser_rejects_broken_js() {
    assert!(parse_js("const x = 1;\n\"#;").is_err());
    assert!(parse_js("(() => { return 1; ").is_err());
}

#[test]
fn all_standalone_js_files_parse_cleanly() {
    let js_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/js");
    let mut count = 0usize;
    for entry in fs::read_dir(&js_dir).expect("read src/js") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|s| s.to_str()) == Some("js") {
            let src = fs::read_to_string(&path).expect("read js file");
            assert_valid_js(&path.display().to_string(), &src);
            count += 1;
        }
    }
    assert!(count > 0, "expected at least one .js file in src/js");
    assert_valid_js("BOOTSTRAP_HOOKS_JS", BOOTSTRAP_HOOKS_JS);
}

#[test]
fn all_hints_js_scripts_and_builders_parse_cleanly() {
    assert_valid_js("HINTS_QUERY_JS", hints::HINTS_QUERY_JS);
    assert_valid_js("INPUTS_QUERY_JS", hints::INPUTS_QUERY_JS);
    assert_valid_js("LINKS_QUERY_JS", hints::LINKS_QUERY_JS);
    assert_valid_js(
        "LINK_JUMP_CLEAR_HIGHLIGHT_JS",
        hints::LINK_JUMP_CLEAR_HIGHLIGHT_JS,
    );
    assert_valid_js(
        "TEXT_JUMP_CLEAR_HIGHLIGHT_JS",
        hints::TEXT_JUMP_CLEAR_HIGHLIGHT_JS,
    );
    assert_valid_js("OUTLINE_QUERY_JS", hints::OUTLINE_QUERY_JS);
    assert_valid_js("jump_heading_js(false)", &hints::jump_heading_js(false));
    assert_valid_js("jump_heading_js(true)", &hints::jump_heading_js(true));
    assert_valid_js("search_jump_js", &hints::search_jump_js(0, 0, 5));

    for input in TRICKY_INPUTS {
        assert_valid_js("text_jump_query_js", &hints::text_jump_query_js(input));
        assert_valid_js(
            "text_jump_highlight_js",
            &hints::text_jump_highlight_js(input),
        );
        assert_valid_js(
            "link_jump_highlight_js",
            &hints::link_jump_highlight_js(input),
        );
        assert_valid_js("link_jump_query_js", &hints::link_jump_query_js(input));
        assert_valid_js("search_page_js", &hints::search_page_js(input));
        assert_valid_js(
            "search_next_js(false)",
            &hints::search_next_js(input, false),
        );
        assert_valid_js("search_next_js(true)", &hints::search_next_js(input, true));
    }
}

#[test]
fn all_reader_js_builders_parse_cleanly() {
    assert_valid_js("reader_extract_js", &reader::reader_extract_js());
    assert_valid_js(
        "reader_overlay_remove_js(false)",
        &reader::reader_overlay_remove_js(false),
    );
    assert_valid_js(
        "reader_overlay_remove_js(true)",
        &reader::reader_overlay_remove_js(true),
    );

    for input in TRICKY_INPUTS {
        let pos = ReaderScrollPos {
            anchor: (*input).to_string(),
            ratio: 0.42,
        };
        assert_valid_js("sync_page_scroll_js", &reader::sync_page_scroll_js(&pos));
        let art = ExtractedArticle {
            title: (*input).to_string(),
            url: format!("https://example.com/{input}"),
            byline: (*input).to_string(),
            markdown: (*input).to_string(),
            html: format!("<p>{input}</p>"),
            scroll_pos: pos.clone(),
        };
        assert_valid_js(
            "reader_overlay_mount_js(None)",
            &reader::reader_overlay_mount_js(
                &art,
                None,
                &crate::term::graphics::TermColors::default(),
                72,
                18,
            ),
        );
        assert_valid_js(
            "reader_overlay_mount_js(Some)",
            &reader::reader_overlay_mount_js(
                &art,
                Some(&pos),
                &crate::term::graphics::TermColors::default(),
                72,
                18,
            ),
        );
    }
}

#[test]
fn all_app_js_scripts_and_builders_parse_cleanly() {
    assert_valid_js("CHECK_ACTIVE_EDITABLE_JS", TEST_CHECK_ACTIVE_EDITABLE_JS);
    assert_valid_js("READ_ACTIVE_INPUT_JS", TEST_READ_ACTIVE_INPUT_JS);
    for input in TRICKY_INPUTS {
        assert_valid_js("write_active_input_js", &test_write_active_input_js(input));
    }
}
