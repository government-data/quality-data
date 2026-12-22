//! Every code has its text in Spanish and English, where the web keeps
//! them: layout codes under `cuts.why` (as `source_column_gone`), reject
//! reasons under `files.rejects`, formats refused at landing under
//! `files.formats`.

use quality_files::{BinaryFormat, LayoutCode, RejectReason};
use serde_json::Value;

const ES: &str = include_str!("../../../packages/feature-quality/src/locales/es.json");
const EN: &str = include_str!("../../../packages/feature-quality/src/locales/en.json");

fn text<'a>(locale: &'a Value, path: &[&str]) -> Option<&'a str> {
    path.iter().try_fold(locale, |v, k| v.get(k))?.as_str()
}

#[test]
fn every_code_has_its_texts() {
    for (lang, raw) in [("es", ES), ("en", EN)] {
        let locale: Value = serde_json::from_str(raw).unwrap();
        for c in LayoutCode::ALL {
            let t = text(&locale, &["cuts", "why", c.code()]);
            assert!(
                t.is_some_and(|t| !t.is_empty()),
                "{lang} cuts.why.{}",
                c.code()
            );
        }
        for r in RejectReason::ALL {
            let t = text(&locale, &["files", "rejects", r.code()]);
            assert!(
                t.is_some_and(|t| !t.is_empty()),
                "{lang} files.rejects.{}",
                r.code()
            );
        }
        for f in BinaryFormat::ALL {
            let t = text(&locale, &["files", "formats", f.code()]);
            assert!(
                t.is_some_and(|t| !t.is_empty()),
                "{lang} files.formats.{}",
                f.code()
            );
        }
    }
}

#[test]
fn codes_serialize_as_their_code() {
    for c in LayoutCode::ALL {
        assert_eq!(
            serde_json::to_value(c).unwrap(),
            Value::String(c.code().into())
        );
    }
    for r in RejectReason::ALL {
        assert_eq!(
            serde_json::to_value(r).unwrap(),
            Value::String(r.code().into())
        );
    }
}
