//! The loop's `Engine`: the window a local model is loaded at, stepped through the same buckets as
//! `app/src/llama.ts`, and the GGUF engine the app supervises. A provider's model has no engine; it only sizes
//! estimates from the window the provider reports.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use draggy_agent::agent_loop::{
    AUX_CONTEXT, Engine, EngineFailure, EngineStart, FixedContext, is_aux, is_remote,
};
use draggy_agent::compaction::FALLBACK_CHARS_PER_TOKEN;
use draggy_agent::context_fit::REPLY_HEADROOM_TOKENS;
use draggy_agent::task_manager::CancelSignal;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::model::{engine_model_name, post};
use crate::chat_gateway::{EnginePort, Serve};

/// The windows a local model is loaded at, smallest first.
pub const CONTEXT_BUCKETS: [i64; 7] = [4096, 8192, 16384, 32768, 65536, 131072, 262144];
/// The window of a model that reports none.
pub const FALLBACK_CONTEXT_LENGTH: i64 = 8192;
const TOKENIZE_URL: &str = "draggy-ai://tokenize";

/// What the engine serves now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Served {
    pub running: bool,
    /// The model is still being loaded, by another chat's start.
    pub loading: bool,
    /// The path of the model file, as the engine reports it.
    pub model: Option<String>,
    pub context_size: i64,
}

/// The GGUF engine as the app runs it: what it serves, and a start as `gguf:start` answers it.
pub trait LocalEngine: Send {
    /// `None` when the engine could not say.
    fn served(&self) -> Option<Served>;
    fn start(&self, model_path: &str, context_size: i64, exact: bool) -> Value;
}

/// The app's engine, through the supervisor the `gguf:*` channels use.
pub struct AppLocalEngine {
    pub app: AppHandle,
}

impl LocalEngine for AppLocalEngine {
    fn served(&self) -> Option<Served> {
        let state = self.app.try_state::<crate::AppState>()?;
        let engines = Arc::clone(&state.engines);
        let status = tauri::async_runtime::block_on(async move { engines.llama().await.status() });
        Some(Served {
            running: status.running,
            loading: status.loading,
            model: status.model.map(|path| path.to_string_lossy().into_owned()),
            context_size: i64::try_from(status.context_size).unwrap_or(i64::MAX),
        })
    }

    fn start(&self, model_path: &str, context_size: i64, exact: bool) -> Value {
        let options =
            json!({ "modelPath": model_path, "contextSize": context_size, "exactContext": exact });
        let started = tauri::async_runtime::block_on(crate::ipc::gguf::start(
            self.app.clone(),
            vec![options],
        ));
        started.unwrap_or_else(|error| json!({ "success": false, "error": error.to_string() }))
    }
}

/// What the app has learned about each local model's window, kept across turns and chats.
#[derive(Debug, Default)]
pub struct Windows {
    loaded: HashMap<String, i64>,
    /// The biggest window a model started at here, learned when a bigger one would not.
    ceilings: HashMap<String, i64>,
    grammar_refused: HashSet<String>,
    fixed: Option<FixedContext>,
}

impl Windows {
    fn under_ceiling(&self, model: &str, size: i64) -> i64 {
        self.ceilings
            .get(model)
            .map_or(size, |ceiling| size.min(*ceiling))
    }

    fn loaded(&self, model: &str) -> i64 {
        self.loaded.get(model).copied().unwrap_or(0)
    }

    /// A change of the fixed window starts every model's tally again.
    fn sync_fixed(&mut self, fixed: Option<FixedContext>) {
        if fixed != self.fixed {
            self.loaded.clear();
            self.fixed = fixed;
        }
    }

    /// `contextSizeFor`.
    pub fn size_for(
        &mut self,
        model: &str,
        prompt_tokens: i64,
        max_context: Option<i64>,
        fixed: Option<FixedContext>,
    ) -> i64 {
        if is_aux(model) {
            return AUX_CONTEXT;
        }
        if is_remote(model) {
            return max_context.unwrap_or(FALLBACK_CONTEXT_LENGTH);
        }
        self.sync_fixed(fixed);
        let size = match fixed {
            Some(FixedContext::Max) => max_context.unwrap_or(FALLBACK_CONTEXT_LENGTH),
            Some(FixedContext::Tokens(tokens)) => tokens,
            None => self.under_ceiling(
                model,
                self.loaded(model)
                    .max(pick_context_size(prompt_tokens, max_context)),
            ),
        };
        self.loaded.insert(model.to_owned(), size);
        size
    }

    /// `peekContextSize`: the window a turn would ask for, without counting it as loaded.
    pub fn peek(
        &self,
        model: &str,
        prompt_tokens: i64,
        max_context: Option<i64>,
        fixed: Option<FixedContext>,
    ) -> i64 {
        match fixed {
            _ if is_aux(model) => AUX_CONTEXT,
            _ if is_remote(model) => max_context.unwrap_or(FALLBACK_CONTEXT_LENGTH),
            Some(FixedContext::Max) => max_context.unwrap_or(FALLBACK_CONTEXT_LENGTH),
            Some(FixedContext::Tokens(tokens)) => tokens,
            None => self.under_ceiling(
                model,
                self.loaded(model)
                    .max(pick_context_size(prompt_tokens, max_context)),
            ),
        }
    }

    /// `limitContextSize`.
    pub fn limit(&mut self, model: &str, size: i64) {
        self.ceilings.insert(model.to_owned(), size);
        self.loaded.insert(model.to_owned(), size);
    }

    /// `nextContextSize`.
    pub fn next(&self, model: &str, max_context: Option<i64>, from: i64) -> Option<i64> {
        if is_remote(model) || is_aux(model) {
            return None;
        }
        let loaded = from.max(self.loaded(model));
        let cap = self.under_ceiling(model, window_ceiling(max_context, 0));
        CONTEXT_BUCKETS
            .into_iter()
            .find(|bucket| *bucket > loaded && *bucket <= cap)
    }

    /// `growContext`.
    pub fn grow(&mut self, model: &str, max_context: Option<i64>, from: i64) -> Option<i64> {
        let next = self.next(model, max_context, from)?;
        self.loaded.insert(model.to_owned(), next);
        Some(next)
    }

    /// `noteEngineStart`: a fresh start may be another engine build, which is asked about grammars again; a bigger
    /// window than asked is kept, and a window that started is one memory allows.
    fn note_start(&mut self, model: &str, fresh: bool, served: Option<i64>) {
        if fresh {
            self.grammar_refused.remove(model);
        }
        let Some(served) = served.filter(|size| *size > 0) else {
            return;
        };
        if served > self.loaded(model) {
            self.loaded.insert(model.to_owned(), served);
        }
        if let Some(ceiling) = self.ceilings.get_mut(model)
            && served > *ceiling
        {
            *ceiling = served;
        }
    }
}

/// `windowCeiling`: how far a window can grow, never below what is loaded.
fn window_ceiling(max_context: Option<i64>, loaded: i64) -> i64 {
    loaded.max(max_context.unwrap_or(FALLBACK_CONTEXT_LENGTH))
}

/// `pickContextSize`: the smallest bucket that holds the prompt and a reply.
pub fn pick_context_size(prompt_tokens: i64, max_context: Option<i64>) -> i64 {
    let cap = window_ceiling(max_context, 0);
    let needed = prompt_tokens + REPLY_HEADROOM_TOKENS;
    CONTEXT_BUCKETS
        .into_iter()
        .find(|bucket| *bucket >= needed)
        .unwrap_or(CONTEXT_BUCKETS[CONTEXT_BUCKETS.len() - 1])
        .min(cap)
}

/// The engine of one turn: shared window knowledge, the app's GGUF engine and the gateway for token counts.
pub struct AppEngine {
    pub windows: Arc<Mutex<Windows>>,
    pub local: Box<dyn LocalEngine>,
    pub serve: Serve,
    pub port: EnginePort,
    pub cancel: CancelSignal,
}

impl AppEngine {
    fn windows(&self) -> MutexGuard<'_, Windows> {
        self.windows.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The served file's name: the engine reports a full path, the app names models by file.
fn file_name(served: &str) -> &str {
    served.rsplit(['/', '\\']).next().unwrap_or(served)
}

impl Engine for AppEngine {
    fn context_size(
        &mut self,
        model: &str,
        chars: i64,
        max_context: Option<i64>,
        fixed: Option<FixedContext>,
    ) -> i64 {
        let tokens = (chars as f64 / FALLBACK_CHARS_PER_TOKEN).ceil() as i64;
        self.windows().size_for(model, tokens, max_context, fixed)
    }

    fn context_size_for_tokens(
        &mut self,
        model: &str,
        prompt_tokens: i64,
        max_context: Option<i64>,
        fixed: Option<FixedContext>,
    ) -> i64 {
        self.windows()
            .size_for(model, prompt_tokens, max_context, fixed)
    }

    fn peek_context_size(
        &mut self,
        model: &str,
        prompt_tokens: i64,
        max_context: Option<i64>,
        fixed: Option<FixedContext>,
    ) -> i64 {
        self.windows()
            .peek(model, prompt_tokens, max_context, fixed)
    }

    fn is_loaded_at(&mut self, model: &str, num_ctx: i64, exact: bool) -> Option<bool> {
        // The auxiliary engine starts itself on the first request the gateway sends it.
        if is_remote(model) || is_aux(model) {
            return Some(true);
        }
        let served = self.local.served()?;
        let Some(path) = served.model.filter(|_| served.running) else {
            return Some(false);
        };
        let target = engine_model_name(model);
        let same = path == target || path == model || file_name(&path) == target;
        // A smaller window the user fixed reloads the model; the engine never runs below the smallest bucket.
        let shrinks = exact && served.context_size > num_ctx.max(CONTEXT_BUCKETS[0]);
        Some(same && !served.loading && !shrinks && served.context_size >= num_ctx)
    }

    fn start(&mut self, model: &str, num_ctx: i64, exact: bool) -> Result<(), String> {
        self.start_with_info(model, num_ctx, exact)
            .map(|_| ())
            .map_err(|failure| failure.message)
    }

    fn gpu_percent(&mut self, _model: &str) -> Option<f64> {
        None
    }

    fn limit_context_size(&mut self, model: &str, size: i64) {
        self.windows().limit(model, size);
    }

    fn next_context_size(&mut self, model: &str, max_context: Option<i64>) -> Option<i64> {
        self.windows().next(model, max_context, 0)
    }

    fn grow_context(&mut self, model: &str, max_context: Option<i64>, from: i64) -> Option<i64> {
        self.windows().grow(model, max_context, from)
    }

    fn start_with_info(
        &mut self,
        model: &str,
        num_ctx: i64,
        exact: bool,
    ) -> Result<EngineStart, EngineFailure> {
        if is_remote(model) {
            return Ok(EngineStart::default());
        }
        if is_aux(model) {
            return Ok(EngineStart {
                context_size: Some(AUX_CONTEXT),
            });
        }
        let started = self.local.start(engine_model_name(model), num_ctx, exact);
        let flag = |key: &str| started[key].as_bool().unwrap_or(false);
        if !flag("success") && !flag("alreadyRunning") {
            let error = &started["error"];
            let message = error
                .as_str()
                .or_else(|| error["message"].as_str())
                .filter(|text| !text.is_empty())
                .unwrap_or("The model engine did not start.");
            return Err(EngineFailure {
                message: message.to_owned(),
                engine_missing: started["kind"] == "engine-missing",
            });
        }
        let served = started["contextSize"].as_i64();
        self.windows()
            .note_start(model, flag("success") && !flag("alreadyRunning"), served);
        Ok(EngineStart {
            context_size: served,
        })
    }

    fn grammar_refused(&mut self, model: &str) -> bool {
        self.windows().grammar_refused.contains(model)
    }

    fn note_grammar_refused(&mut self, model: &str) {
        self.windows().grammar_refused.insert(model.to_owned());
    }

    fn tokenize(&mut self, model: &str, text: &str) -> Option<usize> {
        if is_remote(model) || is_aux(model) {
            return None;
        }
        let body = json!({ "model": engine_model_name(model), "content": text }).to_string();
        let mut reply = post(&self.serve, &self.port, &self.cancel, TOKENIZE_URL, body)?;
        if reply.status(&self.cancel)? != 200 {
            return None;
        }
        let answer: Value = serde_json::from_str(&reply.rest(&self.cancel).ok()?).ok()?;
        answer["tokens"].as_array().map(Vec::len)
    }
}

#[cfg(test)]
mod tests {
    use draggy_agent::token_count::{TokenCache, count_tokens};

    use super::*;

    const LOCAL: &str = "gguf:qwen.gguf";

    #[test]
    fn a_window_steps_through_the_buckets_and_never_shrinks() {
        let mut windows = Windows::default();
        assert_eq!(windows.size_for(LOCAL, 1_000, Some(65_536), None), 4096);
        assert_eq!(windows.size_for(LOCAL, 3_000, Some(65_536), None), 8192);
        assert_eq!(windows.size_for(LOCAL, 10, Some(65_536), None), 8192);
        assert_eq!(windows.peek(LOCAL, 20_000, Some(65_536), None), 32_768);
        assert_eq!(windows.next(LOCAL, Some(65_536), 0), Some(16_384));
        assert_eq!(windows.grow(LOCAL, Some(65_536), 8192), Some(16_384));
        assert_eq!(windows.next(LOCAL, Some(16_384), 0), None);
        assert_eq!(windows.size_for(LOCAL, 200_000, None, None), 16_384);
    }

    #[test]
    fn a_window_that_would_not_start_caps_the_next_ones() {
        let mut windows = Windows::default();
        windows.limit(LOCAL, 8192);
        assert_eq!(windows.size_for(LOCAL, 60_000, Some(131_072), None), 8192);
        assert_eq!(windows.next(LOCAL, Some(131_072), 0), None);
        windows.note_start(LOCAL, true, Some(16_384));
        assert_eq!(windows.next(LOCAL, Some(131_072), 0), None);
        assert_eq!(windows.size_for(LOCAL, 60_000, Some(131_072), None), 16_384);
    }

    #[test]
    fn a_fixed_window_and_a_provider_are_taken_as_given() {
        let mut windows = Windows::default();
        let fixed = Some(FixedContext::Tokens(12_000));
        assert_eq!(windows.size_for(LOCAL, 50_000, Some(65_536), fixed), 12_000);
        assert_eq!(
            windows.size_for(LOCAL, 50, Some(65_536), Some(FixedContext::Max)),
            65_536
        );
        assert_eq!(windows.size_for("@openai/gpt", 50, None, None), 8192);
        assert_eq!(windows.next("@openai/gpt", Some(1_000_000), 0), None);
        assert_eq!(
            windows.size_for("aux:small.gguf", 50, None, None),
            AUX_CONTEXT
        );
        assert_eq!(windows.next("aux:small.gguf", None, 0), None);
    }

    struct Fake(Value);

    impl LocalEngine for Fake {
        fn served(&self) -> Option<Served> {
            Some(Served {
                running: true,
                loading: self.0["loading"] == true,
                model: Some("/models/qwen.gguf".to_owned()),
                context_size: 8192,
            })
        }

        fn start(&self, _model_path: &str, _context_size: i64, _exact: bool) -> Value {
            self.0.clone()
        }
    }

    fn engine(start: Value) -> AppEngine {
        AppEngine {
            windows: Arc::default(),
            local: Box::new(Fake(start)),
            serve: Arc::new(|_, _, _, _| Ok(())),
            port: Arc::new(|_| Box::pin(async { crate::chat_gateway::EngineRoute::at(0) })),
            cancel: CancelSignal::new(),
        }
    }

    #[test]
    fn a_model_still_loading_or_at_a_wider_window_than_the_fixed_one_is_not_loaded() {
        let mut loading = engine(json!({"loading": true}));
        assert_eq!(loading.is_loaded_at(LOCAL, 8192, false), Some(false));
        let mut loaded = engine(json!({}));
        assert_eq!(loaded.is_loaded_at(LOCAL, 4096, true), Some(false));
        assert_eq!(loaded.is_loaded_at(LOCAL, 8192, true), Some(true));
        assert_eq!(loaded.is_loaded_at(LOCAL, 4096, false), Some(true));
    }

    #[test]
    fn a_model_at_its_fixed_window_still_counts_tokens() {
        let mut fixed = engine(json!({}));
        fixed.serve = Arc::new(|_, _, sink, _| {
            sink.head(200, &std::collections::BTreeMap::new());
            sink.chunk(br#"{"tokens":[1,2,3]}"#);
            Ok(())
        });
        fixed.context_size_for_tokens(LOCAL, 10, None, Some(FixedContext::Tokens(8192)));
        let counted = count_tokens(
            &mut TokenCache::default(),
            &mut fixed,
            LOCAL,
            &["a prompt".to_owned()],
            &CancelSignal::new(),
        );
        assert_eq!(counted, Some(vec![3]));
    }

    #[test]
    fn a_start_reports_its_window_and_a_failure_says_why() {
        let mut started = engine(json!({"success": true, "contextSize": 16_384}));
        assert_eq!(started.is_loaded_at(LOCAL, 8192, false), Some(true));
        assert_eq!(started.is_loaded_at(LOCAL, 16_384, false), Some(false));
        assert_eq!(
            started.is_loaded_at("gguf:other.gguf", 10, false),
            Some(false)
        );
        started.note_grammar_refused(LOCAL);
        assert_eq!(
            started.start_with_info(LOCAL, 8192, false),
            Ok(EngineStart {
                context_size: Some(16_384)
            })
        );
        assert!(!started.grammar_refused(LOCAL));
        let mut missing =
            engine(json!({"success": false, "error": "No engine", "kind": "engine-missing"}));
        assert_eq!(
            missing.start_with_info(LOCAL, 8192, false),
            Err(EngineFailure {
                message: "No engine".to_owned(),
                engine_missing: true
            })
        );
    }
}
