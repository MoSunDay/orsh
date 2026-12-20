//! Unit tests for the zero-dependency PikeVM POSIX ERE regex engine.

use crate::regex::regex_search;

#[test]
fn literal_and_substring_match() {
    let m = regex_search("world", "hello world!", false)
        .unwrap()
        .unwrap();
    assert_eq!(m, vec!["world"]);
    assert!(regex_search("xyz", "hello world", false).unwrap().is_none());
}

#[test]
fn anchors_start_and_end() {
    assert!(regex_search("^hello", "hello world", false)
        .unwrap()
        .is_some());
    assert!(regex_search("^world", "hello world", false)
        .unwrap()
        .is_none());
    assert!(regex_search("world$", "hello world", false)
        .unwrap()
        .is_some());
    assert!(regex_search("^hello$", "hello", false).unwrap().is_some());
    assert!(regex_search("^hello$", "hello!", false).unwrap().is_none());
}

#[test]
fn quantifiers_star_plus_question_braces() {
    assert_eq!(
        regex_search("a+", "baaab", false).unwrap().unwrap()[0],
        "aaa"
    );
    assert_eq!(regex_search("ab?c", "ac", false).unwrap().unwrap()[0], "ac");
    assert_eq!(
        regex_search("ab?c", "abc", false).unwrap().unwrap()[0],
        "abc"
    );
    assert_eq!(
        regex_search("a{2,4}", "baaaaab", false).unwrap().unwrap()[0],
        "aaaa"
    );
    assert!(regex_search("^a{3}$", "aa", false).unwrap().is_none());
    assert!(regex_search("^a{3}$", "aaa", false).unwrap().is_some());
    assert!(regex_search("^a{2,}$", "aaaa", false).unwrap().is_some());
}

#[test]
fn alternation_and_capture_groups_for_bash_rematch() {
    let m = regex_search("^([a-z]+)-([0-9]+)\\.(tar|zip)$", "orsh-1042.tar", false)
        .unwrap()
        .unwrap();
    assert_eq!(m, vec!["orsh-1042.tar", "orsh", "1042", "tar"]);
}

#[test]
fn nested_capture_groups() {
    let m = regex_search("((foo|bar)_([0-9]+))", "xx bar_77 yy", false)
        .unwrap()
        .unwrap();
    assert_eq!(m, vec!["bar_77", "bar_77", "bar", "77"]);
}

#[test]
fn character_classes_and_negation() {
    assert_eq!(
        regex_search("^[a-f0-9]+$", "deadbeef09", false)
            .unwrap()
            .unwrap()[0],
        "deadbeef09"
    );
    assert_eq!(
        regex_search("[^0-9]+", "123abc456", false)
            .unwrap()
            .unwrap()[0],
        "abc"
    );
    assert_eq!(
        regex_search("[]a]+", "a]a", false).unwrap().unwrap()[0],
        "a]a"
    );
}

#[test]
fn posix_character_classes() {
    assert!(regex_search("^[[:alpha:]]+[[:digit:]]+$", "abc123", false)
        .unwrap()
        .is_some());
    assert!(regex_search("^[[:xdigit:]]+$", "0aF9", false)
        .unwrap()
        .is_some());
    assert!(regex_search("^[[:space:]]+$", " \t\n", false)
        .unwrap()
        .is_some());
    assert!(regex_search("^[[:alnum:]_]+$", "foo_42", false)
        .unwrap()
        .is_some());
    assert!(regex_search("^[[:upper:]]+$", "ABC", false)
        .unwrap()
        .is_some());
    assert!(regex_search("^[[:lower:]]+$", "abc", false)
        .unwrap()
        .is_some());
}

#[test]
fn case_insensitive_nocasematch() {
    let m = regex_search("^(hello|world)$", "HeLLo", true)
        .unwrap()
        .unwrap();
    assert_eq!(m, vec!["HeLLo", "HeLLo"]);
    assert!(regex_search("^[a-z]+$", "AbC", true).unwrap().is_some());
    assert!(regex_search("^[a-z]+$", "AbC", false).unwrap().is_none());
}

#[test]
fn escapes_and_shorthands() {
    assert!(regex_search("^\\d+-\\w+\\s+end$", "42-ok_1  end", false)
        .unwrap()
        .is_some());
    assert!(regex_search("^a\\.b\\+c$", "a.b+c", false)
        .unwrap()
        .is_some());
}

#[test]
fn utf8_multibyte_matching() {
    let m = regex_search("^(中文)-(.+)$", "中文-测试123", false)
        .unwrap()
        .unwrap();
    assert_eq!(m, vec!["中文-测试123", "中文", "测试123"]);
}

#[test]
fn no_catastrophic_backtracking_redos_immune() {
    // Classic exponential backtracking trap for naive engines: PikeVM stays strictly linear!
    let text = "a".repeat(30);
    let pat = "a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?aaaaaaaaaaaaaaaaaaaa";
    assert!(regex_search(pat, &text, false).unwrap().is_some());
}

#[test]
fn rejects_invalid_regex_syntax() {
    assert!(regex_search("(abc", "abc", false).is_err());
    assert!(regex_search("[abc", "a", false).is_err());
    assert!(regex_search("abc)", "abc", false).is_err());
}

#[test]
fn matches_fzf_pid_regex_from_local_fzf_script() {
    let m = regex_search("^[1-9][0-9]*$", "12345", false)
        .unwrap()
        .unwrap();
    assert_eq!(m, vec!["12345"]);
    assert!(regex_search("^[1-9][0-9]*$", "0123", false)
        .unwrap()
        .is_none());
}

#[test]
fn empty_pattern_and_empty_text() {
    assert_eq!(regex_search("", "abc", false).unwrap().unwrap(), vec![""]);
    assert_eq!(regex_search("^$", "", false).unwrap().unwrap(), vec![""]);
    assert!(regex_search("^$", "a", false).unwrap().is_none());
}

#[test]
fn dot_matches_any_character() {
    assert_eq!(
        regex_search("a.c", "a-c", false).unwrap().unwrap()[0],
        "a-c"
    );
    assert_eq!(
        regex_search("a.c", "a中c", false).unwrap().unwrap()[0],
        "a中c"
    );
}

#[test]
fn alternation_with_empty_branch() {
    assert_eq!(
        regex_search("^(foo|)$", "", false).unwrap().unwrap(),
        vec!["", ""]
    );
    assert_eq!(
        regex_search("^(foo|)$", "foo", false).unwrap().unwrap(),
        vec!["foo", "foo"]
    );
}

#[test]
fn optional_unmatched_group_yields_empty_string() {
    let m = regex_search("^(a)(b)?(c)$", "ac", false).unwrap().unwrap();
    assert_eq!(m, vec!["ac", "a", "", "c"]);
}

#[test]
fn braced_exact_and_range_quantifiers() {
    assert_eq!(
        regex_search("[0-9]{4}-[0-9]{2}-[0-9]{2}", "date: 2026-12-20!", false)
            .unwrap()
            .unwrap()[0],
        "2026-12-20"
    );
    assert!(regex_search("^[a-z]{2,3}$", "abcd", false)
        .unwrap()
        .is_none());
}

#[test]
fn posix_punct_blank_graph_word() {
    assert!(regex_search("^[[:punct:]]+$", "!?,.", false)
        .unwrap()
        .is_some());
    assert!(regex_search("^[[:blank:]]+$", " \t", false)
        .unwrap()
        .is_some());
    assert!(regex_search("^[[:graph:]]+$", "abc!1", false)
        .unwrap()
        .is_some());
    assert!(regex_search("^[[:word:]]+$", "a_Z_9", false)
        .unwrap()
        .is_some());
}

#[test]
fn leftmost_match_priority() {
    let m = regex_search("([0-9]+)", "x12y345", false).unwrap().unwrap();
    assert_eq!(m, vec!["12", "12"]);
}

#[test]
fn literal_brace_when_not_valid_quantifier() {
    assert!(regex_search("^a\\{2\\}$", "a{2}", false).unwrap().is_some());
    assert!(regex_search("^a{x}$", "a{x}", false).unwrap().is_some());
}
