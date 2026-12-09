use super::*;

/// The key events of `keys`: plain characters, and `<esc>`, `<cr>`, `<bs>`,
/// `<del>`, `<tab>`, `<s-tab>`, `<up>`, `<down>`, `<left>`, `<right>`,
/// `<lt>` for a literal `<`, and `<c-x>` for Ctrl-x.
fn parse(keys: &str) -> Vec<KeyEvent> {
    let mut out = Vec::new();
    let mut rest = keys;
    while let Some(c) = rest.chars().next() {
        if c == '<' {
            if let Some(end) = rest.find('>') {
                let name = &rest[1..end];
                let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
                let event = match name {
                    "esc" => Some(plain(KeyCode::Esc)),
                    "cr" => Some(plain(KeyCode::Enter)),
                    "bs" => Some(plain(KeyCode::Backspace)),
                    "del" => Some(plain(KeyCode::Delete)),
                    "tab" => Some(plain(KeyCode::Tab)),
                    "s-tab" => Some(plain(KeyCode::BackTab)),
                    "up" => Some(plain(KeyCode::Up)),
                    "down" => Some(plain(KeyCode::Down)),
                    "left" => Some(plain(KeyCode::Left)),
                    "right" => Some(plain(KeyCode::Right)),
                    "lt" => Some(plain(KeyCode::Char('<'))),
                    _ => name
                        .strip_prefix("c-")
                        .and_then(|k| k.chars().next())
                        .map(|k| KeyEvent::new(KeyCode::Char(k), KeyModifiers::CONTROL)),
                };
                if let Some(event) = event {
                    out.push(event);
                    rest = &rest[end + 1..];
                    continue;
                }
            }
        }
        out.push(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Feed `keys` and return the last key's action.
fn feed(edit: &mut VimEdit, keys: &str) -> Action {
    let mut action = Action::None;
    for key in parse(keys) {
        action = edit.handle_key(key);
    }
    action
}

/// The text and cursor after `keys` on a buffer of `text`.
fn run(text: &str, keys: &str) -> (String, (usize, usize)) {
    let mut edit = VimEdit::new(text);
    feed(&mut edit, keys);
    (edit.text(), at(&edit))
}

fn at(edit: &VimEdit) -> (usize, usize) {
    (edit.cursor().row, edit.cursor().col)
}

fn s(text: &str, row: usize, col: usize) -> (String, (usize, usize)) {
    (text.to_string(), (row, col))
}

// --- Buffer ---

#[test]
fn a_new_buffer_is_in_normal_mode_and_drops_the_final_newline() {
    let edit = VimEdit::new("one\ntwo\n");
    assert_eq!(edit.mode(), Mode::Normal);
    assert_eq!(edit.lines(), ["one", "two"]);
    assert_eq!(edit.text(), "one\ntwo");
    assert_eq!(VimEdit::new("").lines(), [""]);
}

// --- Motions ---

#[test]
fn hjkl_and_arrows_move_and_stop_at_the_edges() {
    assert_eq!(run("abc\ndef", "l").1, (0, 1));
    assert_eq!(run("abc\ndef", "lll").1, (0, 2), "never past the last char");
    assert_eq!(run("abc\ndef", "h").1, (0, 0));
    assert_eq!(run("abc\ndef", "jl").1, (1, 1));
    assert_eq!(run("abc\ndef", "jjk").1, (0, 0));
    assert_eq!(run("abc\ndef", "<down><right><up><left>").1, (0, 0));
    assert_eq!(run("abc\ndef", "<down><right>").1, (1, 1));
}

#[test]
fn j_and_k_keep_the_wanted_column_across_a_short_line() {
    assert_eq!(run("abcdef\nab\nabcdef", "4lj").1, (1, 1));
    assert_eq!(run("abcdef\nab\nabcdef", "4ljj").1, (2, 4));
    // After `$` the cursor follows each line's end.
    assert_eq!(run("ab\nabcdef\nabc", "$j").1, (1, 5));
    assert_eq!(run("ab\nabcdef\nabc", "$jj").1, (2, 2));
}

#[test]
fn counts_repeat_a_motion() {
    assert_eq!(run("abcdefgh", "3l").1, (0, 3));
    assert_eq!(run("a\nb\nc\nd\ne", "3j").1, (3, 0));
    assert_eq!(run("a\nb\nc\nd\ne", "12j").1, (4, 0));
    assert_eq!(run("a\nb\nc\nd\ne", "4j2k").1, (2, 0));
    assert_eq!(
        run("abcdefghijklmnop", "10l").1,
        (0, 10),
        "0 extends a count"
    );
}

#[test]
fn w_b_and_e_move_by_words_and_punctuation() {
    let text = "foo bar, baz";
    assert_eq!(run(text, "w").1, (0, 4));
    assert_eq!(run(text, "ww").1, (0, 7), "punctuation is its own word");
    assert_eq!(run(text, "www").1, (0, 9));
    assert_eq!(run(text, "3w").1, (0, 9));
    assert_eq!(run(text, "e").1, (0, 2));
    assert_eq!(run(text, "ee").1, (0, 6));
    assert_eq!(run(text, "$b").1, (0, 9));
    assert_eq!(run(text, "$bb").1, (0, 7));
    assert_eq!(run(text, "$3b").1, (0, 4));
    // The big-word forms take punctuation along.
    assert_eq!(run(text, "wW").1, (0, 9));
    assert_eq!(run(text, "wE").1, (0, 7));
    assert_eq!(run(text, "$B").1, (0, 9));
}

#[test]
fn word_motions_cross_lines_and_stop_on_empty_ones() {
    assert_eq!(run("foo\n  bar", "w").1, (1, 2));
    assert_eq!(run("foo\n\nbar", "w").1, (1, 0), "an empty line is a word");
    assert_eq!(run("foo\n\nbar", "ww").1, (2, 0));
    assert_eq!(run("foo\nbar", "jb").1, (0, 0));
    assert_eq!(run("foo\n\nbar", "jjb").1, (1, 0));
    assert_eq!(run("foo\nbar", "$e").1, (1, 2));
    assert_eq!(run("foo", "w").1, (0, 2), "the last word ends the motion");
}

#[test]
fn line_motions_0_caret_and_dollar() {
    let text = "  hello world";
    assert_eq!(run(text, "$").1, (0, 12));
    assert_eq!(run(text, "$0").1, (0, 0));
    assert_eq!(run(text, "$^").1, (0, 2));
    assert_eq!(run("ab\ncdef", "2$").1, (1, 3));
}

#[test]
fn gg_and_g_jump_to_the_ends_or_a_counted_line() {
    let text = "a\n  b\nc\nd";
    assert_eq!(run(text, "G").1, (3, 0));
    assert_eq!(run(text, "Ggg").1, (0, 0));
    assert_eq!(run(text, "2G").1, (1, 2), "on the first non-blank");
    assert_eq!(run(text, "3gg").1, (2, 0));
    assert_eq!(run(text, "99G").1, (3, 0));
}

#[test]
fn braces_jump_between_blank_lines() {
    let text = "a\nb\n\nc\nd";
    assert_eq!(run(text, "}").1, (2, 0));
    assert_eq!(run(text, "}}").1, (4, 0));
    assert_eq!(run(text, "G{").1, (2, 0));
    assert_eq!(run(text, "G{{").1, (0, 0));
}

#[test]
fn the_page_keys_move_by_the_pane_height() {
    let text = (0..50)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let mut edit = VimEdit::new(&text);
    edit.set_page(10);
    feed(&mut edit, "<c-d>");
    assert_eq!(at(&edit), (5, 0));
    feed(&mut edit, "<c-f>");
    assert_eq!(at(&edit), (15, 0));
    feed(&mut edit, "<c-u>");
    assert_eq!(at(&edit), (10, 0));
    feed(&mut edit, "<c-b><c-b>");
    assert_eq!(at(&edit), (0, 0));
}

// --- Insert mode ---

#[test]
fn i_a_capital_i_and_capital_a_enter_insert_at_their_places() {
    assert_eq!(run("abc", "liX<esc>"), s("aXbc", 0, 1));
    assert_eq!(run("abc", "laX<esc>"), s("abXc", 0, 2));
    assert_eq!(run("  abc", "$IX<esc>"), s("  Xabc", 0, 2));
    assert_eq!(run("abc", "AX<esc>"), s("abcX", 0, 3));
    assert_eq!(run("", "aX<esc>"), s("X", 0, 0));
}

#[test]
fn esc_and_ctrl_c_leave_insert_mode_one_column_left() {
    let mut edit = VimEdit::new("abc");
    feed(&mut edit, "A");
    assert_eq!(edit.mode(), Mode::Insert);
    assert_eq!(at(&edit), (0, 3));
    feed(&mut edit, "<esc>");
    assert_eq!(edit.mode(), Mode::Normal);
    assert_eq!(at(&edit), (0, 2));
    assert_eq!(
        feed(&mut edit, "i<c-c>"),
        Action::None,
        "ctrl-c only leaves insert"
    );
    assert_eq!(edit.mode(), Mode::Normal);
}

#[test]
fn o_and_capital_o_open_a_line_at_the_same_indent() {
    assert_eq!(run("a\nb", "ox<esc>"), s("a\nx\nb", 1, 0));
    assert_eq!(run("a\nb", "jOx<esc>"), s("a\nx\nb", 1, 0));
    assert_eq!(run("  - a", "o- b<esc>"), s("  - a\n  - b", 1, 4));
    assert_eq!(run("  - a", "O- b<esc>"), s("  - b\n  - a", 0, 4));
}

#[test]
fn insert_mode_types_breaks_lines_and_deletes() {
    assert_eq!(run("", "ihello<cr>world<esc>"), s("hello\nworld", 1, 4));
    assert_eq!(
        run("  ab", "A<cr>c<esc>"),
        s("  ab\n  c", 1, 2),
        "enter keeps the indent"
    );
    assert_eq!(run("abc", "A<bs><bs><esc>"), s("a", 0, 0));
    assert_eq!(
        run("a\nb", "ji<bs><esc>"),
        s("ab", 0, 0),
        "backspace joins lines"
    );
    assert_eq!(run("abc", "i<del><esc>"), s("bc", 0, 0));
    assert_eq!(
        run("a\nb", "A<del><esc>"),
        s("ab", 0, 0),
        "delete joins lines"
    );
    assert_eq!(
        run("åäö", "lix<esc>"),
        s("åxäö", 0, 1),
        "columns are characters"
    );
}

#[test]
fn insert_mode_tab_fills_to_the_next_stop() {
    assert_eq!(run("", "i<tab>x<esc>").0, "  x");
    assert_eq!(run("a", "A<tab>x<esc>").0, "a x");
}

#[test]
fn insert_mode_ctrl_w_and_ctrl_u_delete_backward() {
    assert_eq!(run("foo bar", "A<c-w><esc>").0, "foo ");
    assert_eq!(run("foo bar", "A<c-w><c-w><esc>").0, "");
    assert_eq!(run("foo bar", "A<c-u>x<esc>").0, "x");
    assert_eq!(
        run("a\nb", "ji<c-w><esc>").0,
        "ab",
        "at a line start it joins"
    );
}

#[test]
fn insert_mode_arrows_move_without_leaving_it() {
    let mut edit = VimEdit::new("ab\ncd");
    feed(&mut edit, "i<right><right><down>x");
    assert_eq!(edit.mode(), Mode::Insert);
    assert_eq!(edit.text(), "ab\ncdx");
    feed(&mut edit, "<up><left>y");
    assert_eq!(edit.text(), "ayb\ncdx");
}

// --- Simple edits ---

#[test]
fn x_and_capital_x_delete_characters() {
    assert_eq!(run("abcd", "x"), s("bcd", 0, 0));
    assert_eq!(run("abcd", "2x"), s("cd", 0, 0));
    assert_eq!(run("abcd", "$x"), s("abc", 0, 2));
    assert_eq!(run("abcd", "9x"), s("", 0, 0));
    assert_eq!(run("abcd", "$X"), s("abd", 0, 2));
    assert_eq!(run("", "x"), s("", 0, 0));
}

#[test]
fn r_replaces_under_the_cursor() {
    assert_eq!(run("abc", "rx"), s("xbc", 0, 0));
    assert_eq!(run("abc", "2rx"), s("xxc", 0, 1));
    assert_eq!(
        run("abc", "l5rx"),
        s("abc", 0, 1),
        "too few characters: nothing"
    );
    assert_eq!(run("abc", "r<esc>x"), s("bc", 0, 0), "esc cancels the r");
}

#[test]
fn capital_j_joins_lines_with_one_space() {
    assert_eq!(run("a\n  b\nc", "J"), s("a b\nc", 0, 1));
    assert_eq!(run("a\nb\nc", "3J"), s("a b c", 0, 3));
    assert_eq!(
        run("a\n\nb", "J"),
        s("a\nb", 0, 0),
        "an empty line adds no space"
    );
    assert_eq!(run("a", "J"), s("a", 0, 0));
}

#[test]
fn tilde_flips_case_and_advances() {
    assert_eq!(run("abC", "~"), s("AbC", 0, 1));
    assert_eq!(run("abC", "3~"), s("ABc", 0, 2));
}

#[test]
fn s_and_capital_s_substitute() {
    assert_eq!(run("abc", "sx<esc>"), s("xbc", 0, 0));
    assert_eq!(run("  abc\nd", "Sx<esc>"), s("  x\nd", 0, 2));
}

// --- Operators ---

#[test]
fn dd_deletes_lines_and_p_puts_them_back_as_lines() {
    assert_eq!(run("a\nb\nc", "dd"), s("b\nc", 0, 0));
    assert_eq!(run("a\nb\nc", "2dd"), s("c", 0, 0));
    assert_eq!(run("a\nb\nc", "d2d"), s("c", 0, 0));
    assert_eq!(run("a\nb\nc", "Gdd"), s("a\nb", 1, 0));
    assert_eq!(
        run("a", "dd"),
        s("", 0, 0),
        "the last line leaves an empty buffer"
    );
    assert_eq!(run("a\nb\nc", "ddp"), s("b\na\nc", 1, 0));
    assert_eq!(run("a\nb\nc", "jddP"), s("a\nb\nc", 1, 0));
    assert_eq!(run("a\nb", "dd2p"), s("b\na\na", 1, 0));
}

#[test]
fn yy_yanks_lines_without_moving() {
    let mut edit = VimEdit::new("a\n  b\nc");
    feed(&mut edit, "jllyy");
    assert_eq!(at(&edit), (1, 2));
    assert_eq!(edit.take_yank().as_deref(), Some("  b\n"));
    assert_eq!(edit.take_yank(), None, "handed over once");
    feed(&mut edit, "Gp");
    assert_eq!(edit.text(), "a\n  b\nc\n  b");
    assert_eq!(at(&edit), (3, 2));
    assert_eq!(run("a\nb\nc", "2yyGp").0, "a\nb\nc\na\nb");
    assert_eq!(run("a\nb\nc", "YP").0, "a\na\nb\nc");
}

#[test]
fn a_yank_of_several_lines_says_how_many() {
    let mut edit = VimEdit::new("a\nb\nc");
    feed(&mut edit, "3yy");
    assert_eq!(edit.take_message().as_deref(), Some("3 lines yanked"));
    feed(&mut edit, "yy");
    assert_eq!(edit.take_message(), None);
}

#[test]
fn cc_changes_the_line_and_keeps_its_indent() {
    assert_eq!(run("  abc\nd", "ccx<esc>"), s("  x\nd", 0, 2));
    assert_eq!(run("a\nb\nc", "2ccx<esc>"), s("x\nc", 0, 0));
    assert_eq!(run("a", "ccx<esc>"), s("x", 0, 0));
    assert_eq!(run("a\n", "ccx<esc>"), s("x", 0, 0));
    assert_eq!(
        run("a\n\n", "ccx<esc>").0,
        "x\n",
        "the empty line after stays"
    );
}

#[test]
fn capital_d_and_capital_c_take_the_rest_of_the_line() {
    assert_eq!(run("hello world", "5lD"), s("hello", 0, 4));
    assert_eq!(run("hello world", "5lC!<esc>"), s("hello!", 0, 5));
    assert_eq!(run("hello world", "D"), s("", 0, 0));
}

#[test]
fn d_with_a_motion_deletes_what_the_motion_covers() {
    assert_eq!(run("foo bar baz", "dw"), s("bar baz", 0, 0));
    assert_eq!(run("foo bar baz", "2dw"), s("baz", 0, 0));
    assert_eq!(run("foo bar baz", "d2w"), s("baz", 0, 0));
    assert_eq!(
        run("foo bar baz", "wde"),
        s("foo  baz", 0, 4),
        "e is inclusive"
    );
    assert_eq!(run("foo bar baz", "$db"), s("foo bar z", 0, 8));
    assert_eq!(run("foo bar", "wd0"), s("bar", 0, 0));
    assert_eq!(run("foo bar", "wd$"), s("foo ", 0, 3));
    assert_eq!(run("foo bar", "ld^"), s("oo bar", 0, 0));
    assert_eq!(run("abcdef", "2ldl"), s("abdef", 0, 2));
    assert_eq!(run("abcdef", "2ldh"), s("acdef", 0, 1));
}

#[test]
fn dw_on_the_last_word_of_a_line_stays_on_the_line() {
    assert_eq!(run("foo bar\nbaz", "wdw"), s("foo \nbaz", 0, 3));
}

#[test]
fn d_with_a_line_motion_takes_whole_lines() {
    assert_eq!(run("a\nb\nc\nd", "dj"), s("c\nd", 0, 0));
    assert_eq!(run("a\nb\nc\nd", "jjdk"), s("a\nd", 1, 0));
    assert_eq!(run("a\nb\nc\nd", "jdG"), s("a", 0, 0));
    assert_eq!(run("a\nb\nc\nd", "jjdgg"), s("d", 0, 0));
    assert_eq!(run("a\nb\n\nc", "d}"), s("\nc", 0, 0));
}

#[test]
fn c_with_a_motion_changes_and_enters_insert() {
    let mut edit = VimEdit::new("foo bar");
    feed(&mut edit, "cw");
    assert_eq!(edit.mode(), Mode::Insert);
    assert_eq!(edit.text(), " bar", "cw keeps the space after the word");
    feed(&mut edit, "x<esc>");
    assert_eq!(edit.text(), "x bar");
    assert_eq!(run("foo bar baz", "c2wx<esc>").0, "x baz");
    assert_eq!(
        run("foo bar", "llcwx<esc>").0,
        "fox bar",
        "from inside the word"
    );
    assert_eq!(run("foo bar", "wc$x<esc>").0, "foo x");
    assert_eq!(
        run("foo  bar", "3lcwx<esc>").0,
        "fooxbar",
        "on blanks, the blanks"
    );
}

#[test]
fn y_with_a_motion_yanks_and_p_puts_after_the_cursor() {
    let mut edit = VimEdit::new("foo bar");
    feed(&mut edit, "wyw");
    assert_eq!(edit.take_yank().as_deref(), Some("bar"));
    assert_eq!(at(&edit), (0, 4));
    feed(&mut edit, "0P");
    assert_eq!(edit.text(), "barfoo bar");
    assert_eq!(at(&edit), (0, 2));
    assert_eq!(run("ab", "ylp"), s("aab", 0, 1));
    assert_eq!(run("ab", "yl3p"), s("aaaab", 0, 3));
    assert_eq!(
        run("foo bar", "$yb").1,
        (0, 4),
        "a backward yank moves to its start"
    );
}

#[test]
fn text_objects_take_a_word_or_a_quoted_string() {
    assert_eq!(run("foo bar baz", "wldiw"), s("foo  baz", 0, 4));
    assert_eq!(run("foo bar baz", "wldaw"), s("foo baz", 0, 4));
    assert_eq!(
        run("foo bar", "wdaw"),
        s("foo", 0, 2),
        "no space after: the one before"
    );
    assert_eq!(run("foo bar baz", "wlciwx<esc>").0, "foo x baz");
    assert_eq!(
        run("say \"hi there\" now", "6lci\"x<esc>").0,
        "say \"x\" now"
    );
    assert_eq!(run("say \"hi there\" now", "6lda\"").0, "say  now");
    assert_eq!(
        run("say \"hi\" now", "di\"").0,
        "say \"\" now",
        "from before the quotes"
    );
    let mut edit = VimEdit::new("foo bar baz");
    feed(&mut edit, "wlyiw");
    assert_eq!(edit.take_yank().as_deref(), Some("bar"));
}

#[test]
fn an_operator_followed_by_a_key_that_is_no_motion_is_dropped() {
    assert_eq!(run("abc\ndef", "dzx"), s("bc\ndef", 0, 0));
    assert_eq!(run("abc\ndef", "d<esc>x"), s("bc\ndef", 0, 0));
    assert_eq!(
        run("abc\ndef", "2<esc>x"),
        s("bc\ndef", 0, 0),
        "esc drops a count"
    );
}

#[test]
fn shift_operators_indent_and_dedent_lines() {
    assert_eq!(run("a\nb\nc", ">>"), s("  a\nb\nc", 0, 2));
    assert_eq!(run("a\nb\nc", "2>>"), s("  a\n  b\nc", 0, 2));
    assert_eq!(run("a\nb\nc", ">j"), s("  a\n  b\nc", 0, 2));
    assert_eq!(run("    a\n b\nc", "3<lt><lt>"), s("  a\nb\nc", 0, 2));
    assert_eq!(run("\ta", "<lt><lt>"), s("a", 0, 0));
    assert_eq!(
        run("a\n\nb", "3>>").0,
        "  a\n\n  b",
        "an empty line stays empty"
    );
}

// --- Undo ---

#[test]
fn u_undoes_one_command_and_ctrl_r_redoes_it() {
    let mut edit = VimEdit::new("a\nb\nc");
    feed(&mut edit, "ddx");
    assert_eq!(edit.text(), "\nc");
    feed(&mut edit, "u");
    assert_eq!(edit.text(), "b\nc");
    feed(&mut edit, "u");
    assert_eq!(edit.text(), "a\nb\nc");
    assert_eq!(at(&edit), (0, 0));
    feed(&mut edit, "u");
    assert_eq!(
        edit.take_message().as_deref(),
        Some("already at oldest change")
    );
    feed(&mut edit, "<c-r><c-r>");
    assert_eq!(edit.text(), "\nc");
    feed(&mut edit, "<c-r>");
    assert_eq!(
        edit.take_message().as_deref(),
        Some("already at newest change")
    );
    feed(&mut edit, "2u");
    assert_eq!(edit.text(), "a\nb\nc");
}

#[test]
fn one_u_undoes_a_whole_insert_session() {
    let mut edit = VimEdit::new("a");
    feed(&mut edit, "Ahello<cr>world<esc>");
    assert_eq!(edit.text(), "ahello\nworld");
    feed(&mut edit, "u");
    assert_eq!(edit.text(), "a");
}

#[test]
fn one_u_undoes_a_change_command_with_what_was_typed() {
    assert_eq!(run("foo bar", "cwxyz<esc>u").0, "foo bar");
    assert_eq!(run("a\nb", "oxyz<esc>u").0, "a\nb");
    assert_eq!(run("a\nb", "ccxyz<esc>u").0, "a\nb");
}

#[test]
fn an_insert_session_that_types_nothing_is_no_undo_step() {
    assert_eq!(run("abc", "xi<esc>u").0, "abc");
}

#[test]
fn a_new_change_after_an_undo_drops_the_redo() {
    assert_eq!(run("abc", "xux<c-r>").0, "bc");
}

#[test]
fn the_revision_changes_with_the_text_only() {
    let mut edit = VimEdit::new("abc\ndef");
    let start = edit.revision();
    feed(&mut edit, "jlwb$gg");
    assert_eq!(edit.revision(), start);
    feed(&mut edit, "x");
    let after_x = edit.revision();
    assert_ne!(after_x, start);
    feed(&mut edit, "ia");
    assert_ne!(edit.revision(), after_x);
    let typed = edit.revision();
    feed(&mut edit, "<esc>u");
    assert_ne!(edit.revision(), typed);
}

// --- Visual ---

#[test]
fn v_selects_characters_and_d_y_c_act_on_them() {
    let mut edit = VimEdit::new("hello world");
    feed(&mut edit, "vll");
    assert_eq!(edit.mode(), Mode::Visual);
    assert_eq!(
        edit.selection(),
        Some((Pos::new(0, 0), Pos::new(0, 2), false))
    );
    feed(&mut edit, "d");
    assert_eq!(edit.mode(), Mode::Normal);
    assert_eq!(edit.text(), "lo world");
    assert_eq!(edit.selection(), None);

    let mut edit = VimEdit::new("hello world");
    feed(&mut edit, "wvey");
    assert_eq!(edit.take_yank().as_deref(), Some("world"));
    assert_eq!(at(&edit), (0, 6), "the cursor returns to the start");
    assert_eq!(run("hello world", "vecbye<esc>").0, "bye world");
    assert_eq!(run("ab\ncd", "lvjhd"), s("ad", 0, 1), "across lines");
}

#[test]
fn a_backward_selection_works_and_o_swaps_its_ends() {
    assert_eq!(run("abcdef", "4lvhhd"), s("abf", 0, 2));
    let mut edit = VimEdit::new("abcdef");
    feed(&mut edit, "lvll");
    feed(&mut edit, "o");
    assert_eq!(at(&edit), (0, 1));
    feed(&mut edit, "h");
    assert_eq!(
        edit.selection(),
        Some((Pos::new(0, 0), Pos::new(0, 3), false))
    );
}

#[test]
fn capital_v_selects_lines() {
    let mut edit = VimEdit::new("a\nb\nc\nd");
    feed(&mut edit, "jVj");
    assert_eq!(edit.mode(), Mode::VisualLine);
    assert_eq!(
        edit.selection(),
        Some((Pos::new(1, 0), Pos::new(2, 0), true))
    );
    feed(&mut edit, "d");
    assert_eq!(edit.text(), "a\nd");
    assert_eq!(at(&edit), (1, 0));
    feed(&mut edit, "P");
    assert_eq!(edit.text(), "a\nb\nc\nd", "taken as lines, put as lines");
    assert_eq!(run("a\nb\nc", "VjyGp").0, "a\nb\nc\na\nb");
    assert_eq!(run("  a\nb\nc", "Vjcx<esc>").0, "  x\nc");
}

#[test]
fn visual_shift_indents_the_selected_lines_by_the_count() {
    assert_eq!(run("a\nb\nc", "Vj>"), s("  a\n  b\nc", 0, 2));
    assert_eq!(run("a\nb\nc", "vj2>").0, "    a\n    b\nc");
    assert_eq!(run("    a\n  b", "Vj<lt>").0, "  a\nb");
}

#[test]
fn esc_v_and_capital_v_leave_or_switch_visual_mode() {
    let mut edit = VimEdit::new("abc\ndef");
    feed(&mut edit, "v<esc>");
    assert_eq!(edit.mode(), Mode::Normal);
    feed(&mut edit, "vv");
    assert_eq!(edit.mode(), Mode::Normal);
    feed(&mut edit, "vV");
    assert_eq!(edit.mode(), Mode::VisualLine);
    feed(&mut edit, "v");
    assert_eq!(edit.mode(), Mode::Visual);
    feed(&mut edit, "<c-c>");
    assert_eq!(edit.mode(), Mode::Normal);
}

#[test]
fn visual_text_objects_join_and_put() {
    assert_eq!(run("foo bar baz", "wlviwd").0, "foo  baz");
    assert_eq!(run("a\nb\nc", "VjJ").0, "a b\nc");
    assert_eq!(run("foo bar", "yiwwviwp").0, "foo foo");
    assert_eq!(run("foo bar", "yiwwviwpu").0, "foo bar", "one undo step");
    assert_eq!(run("a\nb\nc", "yyjVp").0, "a\na\nc");
    assert_eq!(run("a", "yyVp").0, "a");
}

// --- Search ---

#[test]
fn slash_searches_forward_and_n_and_capital_n_repeat() {
    let mut edit = VimEdit::new("foo bar\nbar foo\nbaz");
    feed(&mut edit, "/bar");
    assert_eq!(edit.mode(), Mode::Search);
    assert_eq!(edit.cmdline().as_deref(), Some("/bar"));
    feed(&mut edit, "<cr>");
    assert_eq!(edit.mode(), Mode::Normal);
    assert_eq!(at(&edit), (0, 4));
    feed(&mut edit, "n");
    assert_eq!(at(&edit), (1, 0));
    feed(&mut edit, "n");
    assert_eq!(at(&edit), (0, 4), "wraps around");
    feed(&mut edit, "N");
    assert_eq!(at(&edit), (1, 0));
    assert_eq!(edit.search_matches(0), [(4, 7)]);
    assert_eq!(edit.search_matches(2), []);
}

#[test]
fn question_mark_searches_backward() {
    let mut edit = VimEdit::new("foo\nbar\nfoo\nbar");
    feed(&mut edit, "G?foo<cr>");
    assert_eq!(at(&edit), (2, 0));
    feed(&mut edit, "n");
    assert_eq!(at(&edit), (0, 0));
    feed(&mut edit, "N");
    assert_eq!(at(&edit), (2, 0));
}

#[test]
fn search_ignores_case_until_the_pattern_has_an_uppercase_letter() {
    assert_eq!(run("x Foo foo", "/foo<cr>").1, (0, 2));
    assert_eq!(run("x foo Foo", "/Foo<cr>").1, (0, 6));
}

#[test]
fn a_search_that_finds_nothing_says_so_and_stays() {
    let mut edit = VimEdit::new("foo");
    feed(&mut edit, "/nope<cr>");
    assert_eq!(at(&edit), (0, 0));
    assert_eq!(
        edit.take_message().as_deref(),
        Some("pattern not found: nope")
    );
    let mut edit = VimEdit::new("foo");
    feed(&mut edit, "n");
    assert!(edit
        .take_message()
        .is_some_and(|m| m.starts_with("no search pattern")));
}

#[test]
fn esc_cancels_the_search_line_and_clears_the_highlight() {
    let mut edit = VimEdit::new("foo bar");
    feed(&mut edit, "/bar<esc>");
    assert_eq!(edit.mode(), Mode::Normal);
    assert_eq!(at(&edit), (0, 0));
    feed(&mut edit, "/bar<cr>");
    assert_eq!(edit.search_matches(0), [(4, 7)]);
    feed(&mut edit, "<esc>");
    assert_eq!(edit.search_matches(0), []);
    feed(&mut edit, "0n");
    assert_eq!(edit.search_matches(0), [(4, 7)], "n lights it again");
    feed(&mut edit, ":noh<cr>");
    assert_eq!(edit.search_matches(0), []);
}

#[test]
fn a_search_is_a_motion_for_an_operator() {
    assert_eq!(run("foo bar baz", "/baz<cr>0dn").0, "baz");
}

// --- The : line ---

#[test]
fn the_command_line_returns_the_write_and_quit_actions() {
    for (keys, action) in [
        (":w<cr>", Action::Write),
        (":q<cr>", Action::Quit),
        (":q!<cr>", Action::ForceQuit),
        (":wq<cr>", Action::WriteQuit),
        (":x<cr>", Action::WriteQuit),
        ("ZZ", Action::WriteQuit),
        ("ZQ", Action::ForceQuit),
        ("<c-s>", Action::Write),
        ("i<c-s>", Action::Write),
        ("q", Action::Leave),
        ("<cr>", Action::Leave),
        ("i<cr>", Action::None),
        ("v<cr>", Action::None),
        ("<c-c>", Action::Interrupt),
        (":<cr>", Action::None),
        (":w<esc>", Action::None),
    ] {
        let mut edit = VimEdit::new("abc");
        assert_eq!(feed(&mut edit, keys), action, "{keys}");
    }
}

#[test]
fn the_command_line_shows_what_is_typed_and_backspace_closes_it_when_empty() {
    let mut edit = VimEdit::new("abc");
    feed(&mut edit, ":wq");
    assert_eq!(edit.mode(), Mode::Command);
    assert_eq!(edit.cmdline().as_deref(), Some(":wq"));
    assert_eq!(edit.text(), "abc", "typing a command types no text");
    feed(&mut edit, "<bs><bs>");
    assert_eq!(edit.cmdline().as_deref(), Some(":"));
    feed(&mut edit, "<bs>");
    assert_eq!(edit.mode(), Mode::Normal);
    assert_eq!(edit.cmdline(), None);
}

#[test]
fn an_unknown_command_is_refused_with_a_message() {
    let mut edit = VimEdit::new("abc");
    assert_eq!(feed(&mut edit, ":frob<cr>"), Action::None);
    assert_eq!(
        edit.take_message().as_deref(),
        Some("not an editor command: frob")
    );
    feed(&mut edit, "l");
    assert_eq!(edit.take_message(), None, "the next key clears it");
}

#[test]
fn a_number_on_the_command_line_jumps_to_that_line() {
    assert_eq!(run("a\nb\n  c\nd", ":3<cr>").1, (2, 2));
    assert_eq!(run("a\nb\nc", ":99<cr>").1, (2, 0));
    assert_eq!(run("a\nb\nc", ":$<cr>").1, (2, 0));
}

// --- Pane keys ---

#[test]
fn ctrl_w_and_tab_ask_for_a_focus_move_or_a_resize() {
    for (keys, action) in [
        ("<c-w>h", Action::Focus(FocusMove::Left)),
        ("<c-w>l", Action::Focus(FocusMove::Right)),
        ("<c-w><left>", Action::Focus(FocusMove::Left)),
        ("<c-w>w", Action::Focus(FocusMove::Next)),
        ("<c-w>p", Action::Focus(FocusMove::Prev)),
        ("<tab>", Action::Focus(FocusMove::Next)),
        ("<s-tab>", Action::Focus(FocusMove::Prev)),
        ("<c-w><lt>", Action::Resize(Resize::Narrow)),
        ("<c-w>>", Action::Resize(Resize::Widen)),
        ("<c-w>=", Action::Resize(Resize::Reset)),
        ("<c-w>z", Action::None),
    ] {
        let mut edit = VimEdit::new("abc");
        assert_eq!(feed(&mut edit, keys), action, "{keys}");
        assert_eq!(edit.text(), "abc", "{keys}");
    }
}

#[test]
fn tab_types_in_insert_mode_instead_of_moving_focus() {
    let mut edit = VimEdit::new("");
    assert_eq!(feed(&mut edit, "i<tab>"), Action::None);
    assert_eq!(edit.text(), "  ");
}

#[test]
fn the_pending_keys_show_a_half_typed_command() {
    let mut edit = VimEdit::new("a\nb\nc");
    feed(&mut edit, "2d");
    assert_eq!(edit.pending_keys(), "2d");
    feed(&mut edit, "3");
    assert_eq!(edit.pending_keys(), "2d3");
    feed(&mut edit, "<esc>g");
    assert_eq!(edit.pending_keys(), "g");
    feed(&mut edit, "g<c-w>");
    assert_eq!(edit.pending_keys(), "^W");
    feed(&mut edit, "h");
    assert_eq!(edit.pending_keys(), "");
}

// --- Mouse ---

#[test]
fn set_cursor_clamps_into_the_text_and_scroll_lines_moves_rows() {
    let mut edit = VimEdit::new("abc\nde");
    edit.set_cursor(Pos::new(9, 9));
    assert_eq!(at(&edit), (1, 1));
    edit.set_cursor(Pos::new(0, 9));
    assert_eq!(at(&edit), (0, 2));
    edit.scroll_lines(3);
    assert_eq!(at(&edit), (1, 1));
    edit.scroll_lines(-3);
    assert_eq!(at(&edit), (0, 2));
}
