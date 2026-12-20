//! QR010 against what Trino 484 with RE2J (`deprecated.regex-library=RE2J`,
//! as engine-trino runs it) did with each construct, and Java 25's
//! `java.util.regex` (what a person writing the pattern usually expects),
//! both run on 2026-12-20: refused (the rule fails when it runs) or read
//! otherwise are said; what RE2J takes and means alike is not.

use quality_rules_compile::{FieldType, Schema};
use quality_rules_lint::{lint, Code};

fn construct(pattern: &str) -> Option<String> {
    let mut schema = Schema::default();
    schema.fields.insert("Celular".into(), FieldType::Text);
    let quoted = pattern.replace('\'', "''");
    let yaml = format!(
        "dataset: c\nrules:\n  - {{ id: R, field: Celular, check: format, pattern: '{quoted}', alert: ok }}\n"
    );
    let found = lint(&yaml, &schema).findings;
    let regex = found.iter().find(|f| f.code == Code::Regex)?;
    regex
        .values
        .iter()
        .find(|(name, _)| *name == "construct")
        .map(|(_, v)| v.clone())
}

#[test]
fn qr010_says_what_trino_re2j_refuses_or_reads_otherwise() {
    for (pattern, expected) in [
        // backreference: Trino ERROR invalid escape sequence; Java true
        (r#"^(a)\1$"#, Some(r#"\1"#)),
        // backreference_named_k: Trino ERROR invalid escape sequence; Java true
        (r#"^(?<n>a)\k<n>$"#, Some(r#"\k"#)),
        // backreference_in_class: Trino ERROR invalid escape sequence; Java error: Illegal/unsupported escape sequen
        (r#"^[\1]$"#, Some(r#"\1"#)),
        // lookahead: Trino ERROR invalid or unsupported Perl syntax; Java true
        (r#"^a(?=b)"#, Some(r#"(?="#)),
        // negative_lookahead: Trino ERROR invalid or unsupported Perl syntax; Java true
        (r#"^a(?!c)"#, Some(r#"(?!"#)),
        // lookbehind: Trino ERROR invalid named capture; Java true
        (r#"(?<=a)b"#, Some(r#"(?<="#)),
        // negative_lookbehind: Trino ERROR invalid named capture; Java true
        (r#"(?<!c)b"#, Some(r#"(?<!"#)),
        // atomic_group: Trino ERROR invalid or unsupported Perl syntax; Java true
        (r#"^(?>a+)b$"#, Some(r#"(?>"#)),
        // possessive_star: Trino ERROR invalid nested repetition operator; Java true
        (r#"^a*+b$"#, Some(r#"*+"#)),
        // possessive_plus: Trino ERROR invalid nested repetition operator; Java true
        (r#"^a++b$"#, Some(r#"++"#)),
        // possessive_question: Trino ERROR invalid nested repetition operator; Java true
        (r#"^a?+b$"#, Some(r#"?+"#)),
        // possessive_braces: Trino ERROR invalid nested repetition operator; Java true
        (r#"^a{1,2}+b$"#, Some(r#"{1,2}+"#)),
        // plus_in_class: Trino true; Java true
        (r#"^[a*+?]+$"#, None),
        // lookahead_in_class: Trino true; Java true
        (r#"^[(?=]+$"#, None),
        // anchor_A: Trino true; Java true
        (r#"\Aab"#, None),
        // anchor_z_lower: Trino true; Java true
        (r#"ab\z"#, None),
        // anchor_Z_upper: Trino ERROR invalid escape sequence; Java true
        (r#"ab\Z"#, Some(r#"\Z"#)),
        // anchor_Z_upper_newline: Trino ERROR invalid escape sequence; Java true
        (r#"ab\Z"#, Some(r#"\Z"#)),
        // anchor_G: Trino ERROR invalid escape sequence; Java true
        (r#"\Gab"#, Some(r#"\G"#)),
        // named_group_P: Trino true; Java error: Unknown inline modifier near inde
        (r#"^(?P<n>a)$"#, None),
        // named_group_angle: Trino true; Java true
        (r#"^(?<n>a)$"#, None),
        // named_group_quote: Trino ERROR invalid or unsupported Perl syntax; Java error: Unknown inline modifier near inde
        (r#"^(?'n'a)$"#, Some(r#"(?'"#)),
        // unicode_p_L: Trino true; Java true
        (r#"^\p{L}+$"#, None),
        // unicode_p_Lu: Trino true; Java true
        (r#"^\p{Lu}$"#, None),
        // unicode_pL_short: Trino true; Java true
        (r#"^\pL+$"#, None),
        // unicode_P_negated: Trino true; Java true
        (r#"^\P{L}$"#, None),
        // unicode_script_Latin: Trino true; Java error: Unknown character property name {
        (r#"^\p{Latin}+$"#, None),
        // unicode_script_IsLatin: Trino ERROR invalid character class range; Java true
        (r#"^\p{IsLatin}+$"#, Some(r#"\p{IsLatin}"#)),
        // unicode_block_InBasicLatin: Trino ERROR invalid character class range; Java true
        (r#"^\p{InBasicLatin}+$"#, Some(r#"\p{InBasicLatin}"#)),
        // unicode_java_Alpha: Trino ERROR invalid character class range; Java true
        (r#"^\p{Alpha}+$"#, Some(r#"\p{Alpha}"#)),
        // unicode_javaLowerCase: Trino ERROR invalid character class range; Java true
        (r#"^\p{javaLowerCase}+$"#, Some(r#"\p{javaLowerCase}"#)),
        // unicode_Greek: Trino true; Java error: Unknown character property name {
        (r#"^\p{Greek}$"#, None),
        // posix_class: Trino true; Java false
        (r#"^[[:alpha:]]+$"#, None),
        // posix_class_upper: Trino true; Java false
        (r#"^[[:upper:]]$"#, None),
        // class_intersection: Trino false; Java false
        (r#"^[a-z&&[^b]]$"#, Some(r#"&&"#)),
        // class_union_nested: Trino false; Java true
        (r#"^[a[bc]]$"#, Some(r#"[…[…]]"#)),
        // inline_i: Trino true; Java true
        (r#"^(?i)abc$"#, None),
        // inline_i_group: Trino true; Java true
        (r#"^(?i:abc)$"#, None),
        // inline_s: Trino true; Java true
        (r#"^a(?s).b$"#, None),
        // inline_m: Trino true; Java true
        (r#"(?m)^b$"#, None),
        // inline_x: Trino ERROR invalid or unsupported Perl syntax; Java true
        (r#"^(?x) a b $"#, Some(r#"(?x"#)),
        // inline_u: Trino ERROR invalid or unsupported Perl syntax; Java true
        (r#"^(?u)a$"#, Some(r#"(?u"#)),
        // inline_U: Trino true; Java true
        (r#"^(?U)a+$"#, Some(r#"(?U"#)),
        // inline_d: Trino ERROR invalid or unsupported Perl syntax; Java true
        (r#"^(?d)a$"#, Some(r#"(?d"#)),
        // inline_negate: Trino true; Java true
        (r#"^(?i)a(?-i)b$"#, None),
        // comment_group: Trino ERROR invalid or unsupported Perl syntax; Java error: Unknown inline modifier near inde
        (r#"^a(?#note)b$"#, Some(r#"(?#"#)),
        // quote_QE: Trino true; Java true
        (r#"^\Qa.b\E$"#, None),
        // quote_QE_dot: Trino false; Java false
        (r#"^\Qa.b\E$"#, None),
        // digit_d: Trino true; Java true
        (r#"^\d+$"#, None),
        // digit_d_unicode: Trino false; Java false
        (r#"^\d$"#, None),
        // word_w: Trino true; Java true
        (r#"^\w+$"#, None),
        // word_w_accent: Trino false; Java false
        (r#"^\w+$"#, None),
        // space_s: Trino true; Java true
        (r#"^a\sb$"#, None),
        // boundary_b: Trino true; Java true
        (r#"\bab\b"#, None),
        // linebreak_R: Trino ERROR invalid escape sequence; Java true
        (r#"^a\Rb$"#, Some(r#"\R"#)),
        // horizontal_h: Trino ERROR invalid escape sequence; Java true
        (r#"^a\hb$"#, Some(r#"\h"#)),
        // vertical_v: Trino false; Java true
        (r#"^a\vb$"#, Some(r#"\v"#)),
        // grapheme_X: Trino ERROR invalid escape sequence; Java true
        (r#"^\X$"#, Some(r#"\X"#)),
        // hex_braces: Trino true; Java true
        (r#"^\x{41}$"#, None),
        // hex_two: Trino true; Java true
        (r#"^\x41$"#, None),
        // unicode_escape_u: Trino ERROR invalid escape sequence; Java true
        (r#"^\u0041$"#, Some(r#"\u"#)),
        // octal_0: Trino false; Java true
        (r#"^\0101$"#, Some(r#"\0"#)),
        // control_c: Trino ERROR invalid escape sequence; Java true
        (r#"^\cA$"#, Some(r#"\c"#)),
        // escape_e: Trino ERROR invalid escape sequence; Java true
        (r#"^\e$"#, Some(r#"\e"#)),
        // quantifier_open_low: Trino false; Java error: Illegal repetition near index 3
        (r#"^a{,2}$"#, None),
        // quantifier_open_low_literal: Trino true; Java error: Illegal repetition near index 3
        (r#"^a{,2}$"#, None),
        // quantifier_large: Trino ERROR invalid repeat count; Java false
        (r#"^a{1001}$"#, Some(r#"{1001}"#)),
        // recursion: Trino ERROR invalid or unsupported Perl syntax; Java error: Unknown inline modifier near inde
        (r#"^(a(?R)?b)$"#, Some(r#"(?R"#)),
        // conditional: Trino ERROR invalid or unsupported Perl syntax; Java error: Unknown inline modifier near inde
        (r#"^(a)?(?(1)b|c)$"#, Some(r#"(?("#)),
        // lazy: Trino true; Java true
        (r#"^a+?$"#, None),
        // empty_alternative: Trino true; Java true
        (r#"^(a|)$"#, None),
        // dollar_end_newline: Trino false; Java true
        (r#"^ab$"#, None),
        // dot_newline: Trino false; Java false
        (r#"^a.b$"#, None),
        // escaped_plus_quantified: Trino true; Java true
        (r#"^\++$"#, None),
        // escaped_question_plus: Trino true; Java true
        (r#"^a\?+$"#, None),
        // class_intersection_a: Trino false; Java true
        (r#"^[a-z&&[^b]]$"#, Some(r#"&&"#)),
        // class_union_nested_b: Trino false; Java true
        (r#"^[a[bc]]$"#, Some(r#"[…[…]]"#)),
        // backreference_10: Trino false; Java true
        (r#"^(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)\10$"#, Some(r#"\1"#)),
        // escaped_backslash_digit: Trino true; Java true
        (r#"^\\1$"#, None),
        // quantifier_1000: Trino false; Java false
        (r#"^a{1000}$"#, None),
        // property_Is_space: Trino ERROR invalid character class range; Java true
        (r#"^\p{IsAlphabetic}+$"#, Some(r#"\p{IsAlphabetic}"#)),
        // property_Lu_braces_short: Trino true; Java true
        (r#"^\p{L}\P{L}$"#, None),
        // named_group_angle_use: Trino ERROR invalid named capture; Java error: named capturing group is missing
        (r#"^(?<año>a)$"#, Some(r#"(?<año>"#)),
        // ungreedy_U: Trino regexp_extract(aaa) = a (Java: aaa); Java ?
        (r#"(?U)a+"#, Some(r#"(?U"#)),
    ] {
        assert_eq!(construct(pattern).as_deref(), expected, "{pattern}");
    }
}
