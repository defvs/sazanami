//! Japanese EAC logs with deductions, made from the clean Japanese OPS fixture (`eac/utf8/jp/2.log`, EAC 1.8): each
//! change below puts one fault into the Japanese text, and the score must find it, in English, as it does for an
//! English log.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::path::Path;

use szn_rip::log::{self, score};

fn template() -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/logs/ops/eac/utf8/jp/2.log");
    let b = std::fs::read(p).unwrap();
    String::from_utf8(b).unwrap()
}

/// Scores the log with `from` replaced by `to` (each must occur), as a UTF-8 file with BOM like the fixture.
fn details(text: &str, edits: &[(&str, &str)]) -> (i32, Vec<String>) {
    let mut t = text.to_owned();
    for (from, to) in edits {
        assert!(t.contains(from), "{from:?} is not in the template");
        t = t.replace(from, to);
    }
    let parsed = log::parse(t.as_bytes());
    assert_eq!(parsed.language, "jp");
    let s = score::score(&parsed);
    (s.score.unwrap(), s.details())
}

#[test]
fn the_template_is_clean() {
    let (score, details) = details(&template(), &[]);
    assert_eq!(score, 100, "{details:?}");
    assert!(details.iter().all(|d| d.starts_with("[Notice] Translated log from")), "{details:?}");
}

/// Text replacements, the detail line expected and the points it takes.
type Case = (&'static [(&'static str, &'static str)], &'static str, i32);

#[test]
fn each_japanese_fault_is_found() {
    let text = template();
    let cases: &[Case] = &[
        (
            &[("読み込みモード            : セキュアモード", "読み込みモード            : バースト")],
            "Burst mode was used",
            20,
        ),
        (
            &[("ドライブが正確なデータ転送能力を持つ : はい", "ドライブが正確なデータ転送能力を持つ : いいえ")],
            "\"Utilize accurate stream\" should be yes",
            20,
        ),
        (
            &[("オーディオキャッシュを使用できる   : はい", "オーディオキャッシュを使用できる   : いいえ")],
            "\"Defeat audio cache\" should be yes",
            10,
        ),
        (
            &[("C2エラー情報を検出する       : いいえ", "C2エラー情報を検出する       : はい")],
            "C2 pointers were used",
            10,
        ),
        (
            &[(
                "欠落したオフセットサンプルを無音で補完する  : はい",
                "欠落したオフセットサンプルを無音で補完する  : いいえ",
            )],
            "Does not fill up missing offset samples with silence",
            5,
        ),
        (
            &[("曲の先頭と末端の無音領域を削除する      : いいえ", "曲の先頭と末端の無音領域を削除する      : はい")],
            "Deletes leading and trailing silent blocks",
            5,
        ),
        (
            &[("CRC計算で無音のサンプルを使用するか    : はい", "CRC計算で無音のサンプルを使用するか    : いいえ")],
            "Null samples should be used in CRC calculations",
            5,
        ),
        (
            &[(
                "ギャップ情報を取得する            : 前のトラックに追加する",
                "ギャップ情報を取得する            : 検出されませんでした。前のトラックに追加します",
            )],
            "Gap handling was not detected",
            10,
        ),
        (
            &[("ID3 タグを追加する     : いいえ", "ID3 タグを追加する     : はい")],
            "ID3 tags should not be added to FLAC files - they are mainly for MP3 files. FLACs should have vorbis comments for tags instead.",
            1,
        ),
        (
            &[("品質              : 高\n", "品質              : 高\nノーマライズ      : 98 %\n")],
            "Normalization should be not be active",
            100,
        ),
        (
            &[("     テストCRC 91395EF1", "     テストCRC 91395EF2")],
            "Track 03: CRC mismatch: 91395EF2 and 91395EF1",
            30,
        ),
        (
            &[
                ("     テストCRC BF74E49F\n", ""),
                ("     テストCRC 50959519\n", ""),
                ("     テストCRC 91395EF1\n", ""),
                ("     テストCRC 3DC78F9A\n", ""),
                ("     テストCRC DDFD8730\n", ""),
                ("     テストCRC C9882387\n", ""),
            ],
            "Test and copy was not used",
            10,
        ),
        (
            &[("     テストCRC 50959519", "     疑わしい位置 0:02:20\n\n     テストCRC 50959519")],
            "Track 02: Suspicious position(s) found",
            20,
        ),
        (
            &[("     テストCRC 91395EF1", "     タイミングプロブレム 0:01:05\n\n     テストCRC 91395EF1")],
            "Track 03: Timing problem(s) found",
            20,
        ),
        (
            &[("     テストCRC 3DC78F9A", "     消失サンプル\n\n     テストCRC 3DC78F9A")],
            "Track 04: Missing sample(s) found",
            20,
        ),
        (&[("     コピーCRC DDFD8730\n", "     コピーCRC DDFD8730\n     コピー中止\n")], "Track 05: Copy aborted", 100),
    ];
    for (edits, want, points) in cases {
        // The template uses CRLF; the edits are written with `\n`.
        let lf = text.replace("\r\n", "\n");
        let (score, details) = details(&lf, edits);
        assert!(details.iter().any(|d| d.starts_with(want)), "{want:?} not in {details:?}");
        assert_eq!(score, 100 - points, "{want:?}: {details:?}");
    }
}
