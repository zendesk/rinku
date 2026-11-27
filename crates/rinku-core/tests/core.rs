use rinku_core::{DEFAULT_SKIP_TAGS, Mode, Renderer, SHORT_DOMAINS, Scanner, auto_link};

fn link(input: &[u8]) -> Vec<u8> {
    auto_link(input, Mode::All, 0, None, DEFAULT_SKIP_TAGS).unwrap_or_else(|| input.to_vec())
}

#[test]
fn rendering() {
    assert_eq!(
        link(b"www.a.com a@b.com"),
        b"<a href=\"http://www.a.com\">www.a.com</a> <a href=\"mailto:a@b.com\">a@b.com</a>"
    );
    assert_eq!(
        link(b"http://a.com/\"x"),
        b"<a href=\"http://a.com/&quot;x\">http://a.com/\"x</a>"
    );
    assert_eq!(auto_link(b"", Mode::All, 0, None, DEFAULT_SKIP_TAGS), None);
    assert_eq!(
        auto_link(b"ordinary", Mode::All, 0, None, DEFAULT_SKIP_TAGS),
        None
    );
}

#[test]
fn renderer_with_custom_labels_and_changed_input() {
    let mut input = b"http://a.com www.b.com tail".to_vec();
    let mut scanner = Scanner::new(Mode::All, 0);
    let mut renderer = Renderer::default();
    let first = scanner.next(&input, DEFAULT_SKIP_TAGS).unwrap();
    // Labels are inserted unescaped. Attributes stop at the first NUL.
    renderer.link(&input, &first, Some(b"x=\"1\"\0y"), b"<b>\"A\"</b>");
    // Change unread bytes between links, as the Ruby callback path does.
    input[13..17].copy_from_slice(b"WWW.");
    assert!(scanner.next(&input, DEFAULT_SKIP_TAGS).is_none());
    // A shorter final snapshot truncates the suffix.
    input.truncate(16);
    assert_eq!(
        renderer.finish(&input).unwrap(),
        b"<a href=\"http://a.com\" x=\"1\"><b>\"A\"</b></a> WWW"
    );
}

#[test]
fn malformed_html_and_rewind_boundaries() {
    for text in [b"<".as_slice(), b"</", b"<pre", b"<pre>http://a.com"] {
        assert_eq!(link(text), text);
    }
    assert_eq!(
        link(b"<pre/>http://a.com"),
        b"<pre/><a href=\"http://a.com\">http://a.com</a>"
    );
    assert_eq!(
        link(b"a+b@d.com+e@f.com"),
        b"<a href=\"mailto:a+b@d.com\">a+b@d.com</a><a href=\"mailto:+e@f.com\">+e@f.com</a>"
    );
    assert_eq!(
        link(b"HTTP://A.COM WWW.a.com"),
        b"<a href=\"HTTP://A.COM\">HTTP://A.COM</a> WWW.a.com"
    );
    let text = [
        b"&lt;http://www.google.com&gt;)".as_slice(),
        &b"&lt;)".repeat(6),
    ]
    .concat();
    let expected = [
        b"&lt;<a href=\"http://www.google.com&gt;\">http://www.google.com&gt;</a>)".as_slice(),
        &b"&lt;)".repeat(6),
    ]
    .concat();
    assert_eq!(link(&text), expected);
}

#[test]
fn truncated_sequences_and_every_byte() {
    for byte in 0_u8..=255 {
        let text = [&[byte][..], b"www.a.com"].concat();
        let output = auto_link(&text, Mode::All, 0, None, DEFAULT_SKIP_TAGS);
        assert_eq!(
            output.is_some(),
            !byte.is_ascii_alphanumeric() && byte != b'<',
            "prefix byte {byte}"
        );
    }
    for suffix in [
        b"\xe2".as_slice(),
        b"\xe2\x80",
        b"\xe3",
        b"\xe3\x80",
        b"\xef",
        b"\xef\xbb",
    ] {
        for prefix in [b"http://a.com/".as_slice(), b"www.a.com/", b"http://a.com"] {
            let text = [prefix, suffix].concat();
            let expected = if prefix == b"http://a.com" {
                // A high byte after the domain makes this candidate invalid.
                text.clone()
            } else {
                // After `/`, the parser keeps incomplete UTF-8 bytes in the URL and label.
                let scheme = if prefix.starts_with(b"www.") {
                    b"http://".as_slice()
                } else {
                    b""
                };
                [b"<a href=\"", scheme, &text, b"\">", &text, b"</a>"].concat()
            };
            assert_eq!(link(&text), expected);
        }
    }
    for byte in 0..=255 {
        let prefix = b"http://a.com/";
        let text = [prefix.as_slice(), &[byte], b" a@b.com www.a.com"].concat();
        for mode in [Mode::All, Mode::Urls, Mode::Emails] {
            let mut expected = Vec::new();
            if !matches!(mode, Mode::Emails) {
                let excluded = b" \t\r\n\x0b\x0c<?!.,;\0\"')]}".contains(&byte);
                expected.push(0..prefix.len() + usize::from(!excluded));
            }
            // An unterminated tag consumes the rest of the input in every mode.
            if byte != b'<' {
                let email_start = prefix.len() + 2;
                let email_end = email_start + b"a@b.com".len();
                if !matches!(mode, Mode::Urls) {
                    expected.push(email_start..email_end);
                }
                if !matches!(mode, Mode::Emails) {
                    expected.push(email_end + 1..text.len());
                }
            }
            for flags in [0, SHORT_DOMAINS] {
                let mut scanner = Scanner::new(mode, flags);
                let ranges: Vec<_> = std::iter::from_fn(|| scanner.next(&text, DEFAULT_SKIP_TAGS))
                    .map(|link| link.range)
                    .collect();
                assert_eq!(ranges, expected, "byte {byte}, {mode:?}, flags {flags}");
            }
        }
    }
}

#[test]
fn bounded_arbitrary_bytes_have_valid_link_ranges() {
    // Use bounded inputs and a fixed seed so Miri runs are reproducible.
    let mut random = 0x1234_5678_u64;
    let count = if cfg!(miri) { 64 } else { 4096 };
    for iteration in 0..count {
        let mut text = Vec::new();
        for _ in 0..iteration % 256 {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            text.push(random as u8);
        }
        if iteration % 2 == 0 {
            text.extend_from_slice(b" www.a.com http://b.com a@b.com");
        }
        for mode in [Mode::All, Mode::Urls, Mode::Emails] {
            let mut scanner = Scanner::new(mode, iteration as u32);
            let mut end = 0;
            while let Some(link) = scanner.next(&text, DEFAULT_SKIP_TAGS) {
                assert!(link.range.start >= end);
                assert!(link.range.end > link.range.start);
                assert!(link.range.end <= text.len());
                end = link.range.end;
            }
        }
    }
}

#[test]
fn repeated_at_rejection_preserves_later_candidates() {
    let input = b"a@".repeat(if cfg!(miri) { 128 } else { 16_000 });
    assert_eq!(
        auto_link(&input, Mode::All, 0, None, DEFAULT_SKIP_TAGS),
        None
    );
    assert_eq!(
        link(b"a@b@c.com"),
        b"a@<a href=\"mailto:b@c.com\">b@c.com</a>"
    );
    assert_eq!(
        link(b"a@b@c.com later@d.com"),
        b"a@<a href=\"mailto:b@c.com\">b@c.com</a> <a href=\"mailto:later@d.com\">later@d.com</a>"
    );
}

#[test]
fn adjacent_urls_and_html_preserve_trimming_and_skipped_tags() {
    let count = if cfg!(miri) { 64 } else { 16_000 };
    let input = b"http://a.com<br>www.b.com<br>".repeat(count);
    let expected = b"<a href=\"http://a.com\">http://a.com</a><br><a href=\"http://www.b.com\">www.b.com</a><br>".repeat(count);
    for mode in [Mode::All, Mode::Urls] {
        assert_eq!(
            auto_link(&input, mode, 0, None, DEFAULT_SKIP_TAGS),
            Some(expected.clone())
        );
    }
    for (input, expected) in [
        (
            b"http://a.com?<br>http://b.com".as_slice(),
            b"<a href=\"http://a.com\">http://a.com</a>?<br><a href=\"http://b.com\">http://b.com</a>".as_slice(),
        ),
        (
            b"www.a.com&amp;<code>http://b.com</code>www.c.com",
            b"<a href=\"http://www.a.com\">www.a.com</a>&amp;<code>http://b.com</code><a href=\"http://www.c.com\">www.c.com</a>",
        ),
        (
            b"http://a.com/<",
            b"<a href=\"http://a.com/\">http://a.com/</a><",
        ),
    ] {
        assert_eq!(link(input), expected);
    }
}

#[test]
fn repeated_www_rejection_preserves_later_candidates() {
    let prefix = b"www.".repeat(if cfg!(miri) { 64 } else { 16_000 });
    for boundary in [b"\xc3\xa9".as_slice(), b"\xff", b"\xe2", b"\xe2\x80"] {
        let rejected = [prefix.as_slice(), boundary].concat();
        for mode in [Mode::All, Mode::Urls] {
            assert_eq!(auto_link(&rejected, mode, 0, None, DEFAULT_SKIP_TAGS), None);
        }
        let input = [
            rejected.as_slice(),
            b"http://a.com <pre>www.hidden.com</pre>www.b.com a@c.com",
        ]
        .concat();
        let expected = [
            rejected.as_slice(),
            b"<a href=\"http://a.com\">http://a.com</a> <pre>www.hidden.com</pre><a href=\"http://www.b.com\">www.b.com</a> <a href=\"mailto:a@c.com\">a@c.com</a>",
        ]
        .concat();
        assert_eq!(link(&input), expected);
    }
}

#[test]
fn nested_www_candidates_keep_valid_boundaries() {
    for (input, expected) in [
        (
            b"www.www.com\xe2\x80\x8cwww.b.com".as_slice(),
            b"<a href=\"http://www.www.com\">www.www.com</a>\xe2\x80\x8c<a href=\"http://www.b.com\">www.b.com</a>".as_slice(),
        ),
        (
            b"www.www.com/\xc3\xa9",
            b"<a href=\"http://www.www.com/\xc3\xa9\">www.www.com/\xc3\xa9</a>",
        ),
        (
            b"www.www.",
            b"<a href=\"http://www.www\">www.www</a>.",
        ),
        (
            b"www.www.\xffa@b.com",
            b"www.www.\xff<a href=\"mailto:a@b.com\">a@b.com</a>",
        ),
    ] {
        assert_eq!(link(input), expected);
    }
}

#[test]
fn schemes_preserve_c_case_folding_and_rejected_near_matches() {
    for (input, accepted) in [
        (b"HtTp://a.com".as_slice(), true),
        (b"hTtPs://a.com", true),
        (b"FtP://a.com", true),
        (b"mailto://a.com", false),
        (b"httpx://a.com", false),
        (b"xhttp://a.com", false),
    ] {
        for mode in [Mode::All, Mode::Urls, Mode::Emails] {
            let expected = if accepted && !matches!(mode, Mode::Emails) {
                [b"<a href=\"".as_slice(), input, b"\">", input, b"</a>"].concat()
            } else {
                input.to_vec()
            };
            assert_eq!(
                auto_link(input, mode, 0, None, DEFAULT_SKIP_TAGS)
                    .unwrap_or_else(|| input.to_vec()),
                expected,
                "{input:?}, {mode:?}"
            );
        }
    }
}

#[test]
fn trimming_immediately_around_seven_pass_limit() {
    // Keep these trim results in sync with the C compatibility test.
    for passes in [6_usize, 7, 8] {
        for (suffix, retained) in [
            (
                b")".repeat(passes),
                if passes > 7 { b")".as_slice() } else { b"" },
            ),
            (
                b"&lt;)".repeat(passes - 1),
                if passes > 7 { b"&lt;".as_slice() } else { b"" },
            ),
        ] {
            let input = [b"http://a.com".as_slice(), &suffix].concat();
            let label = [b"http://a.com".as_slice(), retained].concat();
            // After seven trim passes, C keeps any remaining suffix in the href and label.
            let expected = [
                b"<a href=\"".as_slice(),
                &label,
                b"\">",
                &label,
                b"</a>",
                &suffix[retained.len()..],
            ]
            .concat();
            for mode in [Mode::All, Mode::Urls, Mode::Emails] {
                let output = auto_link(&input, mode, 0, None, DEFAULT_SKIP_TAGS)
                    .unwrap_or_else(|| input.clone());
                assert_eq!(
                    output,
                    if matches!(mode, Mode::Emails) {
                        &input
                    } else {
                        &expected
                    }
                    .as_slice(),
                    "{passes} passes, {suffix:?}, {mode:?}"
                );
            }
        }
    }
}

#[test]
fn competing_active_bytes_at_exact_chunk_edges() {
    // Compare C's output in each mode to test candidate selection at chunk boundaries.
    type Candidate = (&'static [u8], usize, [&'static [u8]; 3]);
    let first_group: &[Candidate] = &[
        (
            b"<pre>http://hidden.com</pre>",
            0,
            [b"<pre>http://hidden.com</pre>"; 3],
        ),
        (
            b"www.a.com",
            0,
            [
                b"<a href=\"http://www.a.com\">www.a.com</a>",
                b"<a href=\"http://www.a.com\">www.a.com</a>",
                b"www.a.com",
            ],
        ),
        // Uppercase `WWW` stays literal in every mode.
        (b"WWW.a.com", 0, [b"WWW.a.com"; 3]),
    ];
    let second_group: &[Candidate] = &[
        (
            b"http://b.com",
            4,
            [
                b"<a href=\"http://b.com\">http://b.com</a>",
                b"<a href=\"http://b.com\">http://b.com</a>",
                b"http://b.com",
            ],
        ),
        (
            b"a@b.com",
            1,
            [
                b"<a href=\"mailto:a@b.com\">a@b.com</a>",
                b"a@b.com",
                b"<a href=\"mailto:a@b.com\">a@b.com</a>",
            ],
        ),
    ];
    for offset in [255, 256, 257] {
        for first in first_group {
            for second in second_group {
                // Test both candidate orders. The scanner can find either search group first.
                for (first, second) in [(first, second), (second, first)] {
                    let padding = vec![b' '; offset - first.1];
                    let input = [padding.as_slice(), first.0, b" ", second.0].concat();
                    assert_eq!(input[offset], first.0[first.1]);
                    for (i, mode) in [Mode::All, Mode::Urls, Mode::Emails]
                        .into_iter()
                        .enumerate()
                    {
                        let expected = [padding.as_slice(), first.2[i], b" ", second.2[i]].concat();
                        assert_eq!(
                            auto_link(&input, mode, 0, None, DEFAULT_SKIP_TAGS)
                                .unwrap_or_else(|| input.clone()),
                            expected,
                            "offset {offset}, {:?} then {:?}, {mode:?}",
                            first.0,
                            second.0
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn active_search_chunk_boundaries() {
    for length in [31, 32, 255, 256, 257, 511, 512, 513] {
        let prefix = vec![b'x'; length];
        let input = [prefix.as_slice(), b" http://a.com www.b.com a@b.com"].concat();
        let expected = [prefix.as_slice(), b" <a href=\"http://a.com\">http://a.com</a> <a href=\"http://www.b.com\">www.b.com</a> <a href=\"mailto:a@b.com\">a@b.com</a>"].concat();
        assert_eq!(link(&input), expected);
    }
}
