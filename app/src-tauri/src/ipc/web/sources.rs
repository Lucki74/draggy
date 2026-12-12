//! The renderer's shapes for paper, wiki and code search. The requests and parsers are core's
//! (`draggy_web::sources::search_source`).

use draggy_web::sources::{SourceOutcome, SourceResult};
use serde_json::{Value, json};

/// The renderer's shape for one source row. Fields the parser left out are left out here too.
pub fn result_json(row: &SourceResult) -> Value {
    let mut out = json!({
        "title": row.title,
        "url": row.url,
        "snippet": row.snippet,
        "source": row.source,
    });
    if let Some(year) = row.year {
        out["year"] = json!(year);
    }
    if let Some(authors) = &row.authors {
        out["authors"] = json!(authors);
    }
    if let Some(doi) = &row.doi {
        out["doi"] = json!(doi);
    }
    if let Some(pdf) = &row.pdf {
        out["pdf"] = json!(pdf);
    }
    out
}

pub fn outcome_json(outcome: &SourceOutcome) -> Value {
    json!({
        "results": outcome.results.iter().map(result_json).collect::<Vec<_>>(),
        "provider": outcome.provider,
        "tried": outcome.tried,
        "status": outcome.status.as_str(),
    })
}
