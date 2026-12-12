//! Whether a reply the window cut off is carried on in a bigger one: a port of `src/agent/autoContinue.ts`.

/// The window a cut reply ran out in, and whether a bigger one is there to grow into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutOfContextInfo {
    pub loaded: i64,
    pub model_max: Option<i64>,
    pub used: i64,
    pub can_grow: bool,
}

/// The window an automatic continuation loads, or `None` when the cut reply should stay as it is.
pub fn auto_continue_window(
    cut: Option<&OutOfContextInfo>,
    next_window: Option<i64>,
) -> Option<i64> {
    let cut = cut.filter(|cut| cut.can_grow)?;
    next_window.filter(|next| *next > cut.loaded)
}
