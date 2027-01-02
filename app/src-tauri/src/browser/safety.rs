//! What the agent may act on: fields that are the user's to fill, clicks that look like payments or
//! sends, and how fast it may act. An ordinary click or typed text needs no question on any site.
//! Decisions are logged as categories and hosts only, never labels or values.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use tauri::Url;

use super::keys::Activation;

const SCOPE: &str = "browser.safety";
const CLICKABLE: &[&str] = &[
    "button", "link", "menuitem", "checkbox", "switch", "tab", "option", "area",
];
/// Roles that mostly hold something to read, such as a headline or the subject of a mail.
const READABLE: &[&str] = &["link", "option", "tab", "area"];
/// A longer name on one of these is a sentence, not what the press does, unless it is still short and starts with what
/// the press does or names a price.
const MOST_WORDS: usize = 3;
const MOST_WORDS_OF_ACTION: usize = 5;

static SENSITIVE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(^|[^a-z])(card|cvv|cvc|iban|ssn|passport|token|secret|api[-_ ]?key|otp|passcode|pin|password|passwd)s?([^a-z]|$)")
        .expect("valid pattern")
});
static SENSITIVE_AUTOCOMPLETE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(cc-|one-time-code|current-password|new-password)").expect("valid pattern")
});
static RISKY_LATIN: LazyLock<Regex> = LazyLock::new(|| {
    let words = [
        "pay|buy|purchase|checkout|delete|erase|remove|discard|deactivate|send|publish|submit|subscribe|unsubscribe|donate|confirm|transfer|withdraw|wipe|revoke|unpublish|deploy",
        // An "order" is mostly a thing to look at, and closing or cancelling mostly harmless, so only these count.
        r"(place|complete|finish) (your |the |my |an )?order|order (now|it|again|online)|book now|place (a |your )?bid|merge pull request|(close|cancel|end) (your |the |my |this )?(account|subscription|membership|plan|order|booking|appointment|reservation)|(empty|move to) (the )?(trash|bin)",
        "payer|acheter|commander|supprimer|effacer|résilier|vider|valider la commande|envoyer|publier|soumettre|confirmer",
        "pagar|comprar|pedir|eliminar|borrar|quitar|vaciar|enviar|publicar|confirmar",
        "bezahlen|zahlen|kaufen|bestellen|löschen|entfernen|senden|absenden|abschicken|veröffentlichen|abonnieren|spenden|bestätigen|kündigen|überweisen|zur kasse|verwerfen|leeren|bestellung aufgeben",
        "paga|acquista|ordina ora|compra ora|effettua ordine|spedisci|svuota|elimina|cancella|rimuovi|invia|pubblica|conferma|excluir|apagar|remover",
        // A "post" is mostly something to read, so only the verb counts.
        r"post (comment|reply|review|message|update|now|it)",
        r"(close|cancel|block) (your |the |my |this )?card|(squash|rebase) and merge|confirm merge|force[- ]push|factory reset|make public|visibility to public",
    ];
    // Words that say what a press does only where they start the name, and ones only where they are all of it.
    let first = r"approve|authori[sz]e|accept and|i agree|reserve|rent now|start (your |my |a )?(free )?trial|upgrade (to|now|plan|account)|apply for|set up autopay|reset (all|my|your|the)|clear (all|history|data)|sell|unfriend|block user|leave (group|team|organi[sz]ation)|regenerate|archive this|close (pull request|issue|with comment)|create pull request|run workflow|reply all";
    let whole = r"book|proceed|tweet|comment|reset|order[\W\d_]*";
    Regex::new(&format!(
        r"(?i)\b({})\b|^\W*post\b(\s+[^\W\d]|\W*$)|^\W*({first})\b|^\W*({whole})\W*$",
        words.join("|")
    ))
    .expect("valid pattern")
});
/// What a button does that costs, takes away or changes who may do what. On a link the same words are mostly a headline.
static RISKY_BUTTON: LazyLock<Regex> = LazyLock::new(|| {
    let first = [
        "refund|(request|issue) (a |the |full |partial )*(refund|credit)|mark as paid|downgrade|switch to (annual|yearly|monthly|pro|premium|free|paid|business|team)|turn (off|on) auto[- ]?(pay|renew)",
        "(complete|confirm|finish) (your |the |my |this )?(booking|reservation|payment|purchase|sale)|request to book|(cancel|end) (your |the |my |this )?(trip|flight|visit|class|policy|service|contract)",
        r"drop (table|database|index|column|collection|schema)|truncate|purge|destroy|terminate|(stop|restart|reboot|shut down|kill) (the |this )?(server|instance|machine|service|database|cluster|vm|container)|shut down|reboot|roll ?back|redeploy|promote to|go live|release v?\d",
        r"(re)?send (the |an )?invit\w*|invite (a |new )?(member|user|collaborator|people|teammate|guest)|make (an? )?(owner|admin)|transfer owner|(suspend|ban|mute|kick|warn|disable|deactivate|lock) (the |this |your |my )?(user|account|member|project|2fa|two)|disable (2fa|two-factor|mfa)|leave (the |this )?(workspace|server|project|channel|company|community)",
        "(rotate|roll|reset|regenerate) (the |this |api |secret |card )*(key|token|secret|password|pin)|archive (the |this )?(project|repository|workspace|team)|(sign|log) out (everywhere|of all)|broadcast|repost|share now",
        // Mail, a calendar, a trip and taxes.
        r"block (the |this )?(sender|contact|caller|number)|report (phishing|spam|junk)|rsvp|cancel (the |this |my )?(meeting|event|call)|(accept|decline) (the |this )?(invite|meeting|event)|check in (now|online|for)|upgrade (my |your |the )?(seat|cabin|room)|hold (my |this |the )?(fare|seat|price)|book (this|my) \w+|change (my |this |the )?(flight|booking|reservation)|(e-?)?file (my |your |the |a )?(tax(es)?|return|extension|claim|appeal|complaint)|e-?file|request (an |the )?extension",
        // A bank and a shop.
        "(make|schedule|set up|stop|send|authori[sz]e) (a |an |the |this |your |my )?(new |one-time |recurring |automatic )?(payment|direct debit|standing order|wire|transfer)|add (a |new )*(payee|beneficiary|recipient)|(un)?freeze (the |this |my |your )?(card|account)|report (the |this |my )?card|(order|replace|activate) (a |the |my )?(new )?card|return (this |the |an )?items?|(redeem|use) (my |your |the )?(points|gift card|rewards)",
        // A course.
        "(turn|hand) in|unsubmit|(un|dis)?enroll?|register for|drop (the |this |my )?(course|class|student)|(start|begin|end|finish|reset) (the |this |my )?(quiz|exam|attempt|assessment)|(finali[sz]e|release|publish|lock) (the |all )*(grades?|scores?|gradebook)|mark (as )?(absent|present|spam)|excuse (the )?absence|notify (all|everyone|parents|students|users)",
        "(accept|decline|reject) (the |this |your )?(offer|invitation|request|application|post|comment|changes)|(sign|give) (the |this |your |my )?(consent|permission|form|waiver|agreement|contract|document|petition)|i consent|consent to|opt out",
        // A visit to a doctor.
        "(book|request|reschedule) (an |the |this |your |my )?(appointment|visit|slot|session)|(take|hold|claim) this (slot|time|seat)|(join|add to) (the )?wait ?list|(request|order) (a |the |my )?(refill|records|transcript)|refill (the |this |my )?(prescription|medication)|stop (the |this |my )?medication|(share|release) (the |my |all )*(records?|results|location)|start (the |my )?video|(change|switch) (my |the )?(plan|pharmacy)",
        // A forum.
        "(perma|shadow)ban|ban (for|permanently)|nuke|disband|demote|(make|add) (an? )?(moderator|mod)|(lock|close|merge|move) (the |this )?(threads?|topics?|conversation|issue)|report (to|user|post|comment)",
        // A cloud console.
        r"force (stop|delete|merge|new|restart)|empty (the |this )?bucket|(create|launch) (an? |the |new )*(instance|cluster|database|vm|server|access key|api key|token)|scale (down|to \d)|(attach|detach) (the |this )?(volume|disk|policy|role|network|instance)|release (the |this )?(ip|address)|rotate (the )?(credentials?|certificates?)|make .{1,30} public|(open|expose) to (the )?(internet|public|world)|allow all (traffic|access|inbound|outbound|connections)|(disable|turn off) (the |all )?(delet(e|ion) protection|protection|backups?|firewall|encryption|versioning|logging|monitoring|alerts)",
        "restore (the |this |a )?(snapshot|backup|database|version|from)|fail ?over|drain|cordon|deallocate|undeploy|decommission|(invalidate|flush) (the )?cache|apply changes|promote (the )?(replica|standby|user|member)|enable billing|upgrade (the |this )?(cluster|database|instance|server)|schedule deletion|move to another",
    ];
    let whole = "merge|block|ban|kick|suspend|terminate";
    Regex::new(&format!(
        r"(?i)^\W*({})\b|^\W*({whole})\W*$",
        first.join("|")
    ))
    .expect("valid pattern")
});
/// A price that only sorts, narrows or picks from a list, or says what something costs.
static PRICE_FILTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\W*(under|over|below|above|up to|less than|more than|price|costs?|estimated|usage|filter|select|choose|show|view|see|compare)\b|\d\s?[$€£]?\s?[–—-]\s?[$€£]?\s?\d|\bper (hour|minute|second|request|gb)\b")
        .expect("valid pattern")
});
/// Names that hold such a word and only lead to a list or say how things are.
static LIST_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b((purchase|transfer) (history|orders?)|delete protection|pay ?(stub|slip|period)s?|confirm (my |your )?(choices|preferences)|remove (the )?background)\b").expect("valid pattern")
});
static PRICE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[$€£¥₽₹₩]\s?\d|\d\s?([€£¥₽₹₩]|(usd|eur|gbp|chf|руб)\b)")
        .expect("valid pattern")
});
static RISKY_OTHER: LazyLock<Regex> = LazyLock::new(|| {
    let words = [
        "оплат|купить|заказ|удал|отправ|опублик|подать|подписа|пожертв|подтверд|очист|стереть|перевести деньги",
        "削除|購入|注文|支払|送信|投稿|公開|申し込|申込|確定|寄付|決済|退会|消去|取り消|空にする",
        "删除|刪除|购买|購買|支付|付款|下单|下單|发送|發送|发布|發布|提交|订阅|訂閱|捐款|确认|確認|清空|转账|轉帳|移除|结算|結算|发表|發表|注销|註銷",
        "삭제|구매|결제|주문|전송|보내기|게시|제출|구독|기부|송금|탈퇴|제거|지우기|등록",
        "🗑",
    ];
    Regex::new(&format!("(?i)({})", words.join("|"))).expect("valid pattern")
});
/// What a link to something to read ends with.
static READ_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(guide|tutorial|faq|docs|documentation|help|shortcuts|thread)\W*$|\?\s*$")
        .expect("valid pattern")
});
static BIN_ICON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(trash|bin)\b").expect("valid pattern"));

/// Why a field is the user's to fill in, or None. `attrs` is what the page says about the field.
pub fn sensitive_field(attrs: &Value) -> Option<&'static str> {
    let field = |key: &str| attrs.get(key).and_then(Value::as_str).unwrap_or_default();
    let (rule, message) = if field("type").eq_ignore_ascii_case("password") {
        ("password", "a password field")
    } else if SENSITIVE_AUTOCOMPLETE.is_match(field("autocomplete")) {
        ("autocomplete", "a card, password or one-time code field")
    } else if ["name", "id", "placeholder", "label"]
        .iter()
        .any(|key| SENSITIVE_NAME.is_match(field(key)))
    {
        ("attr-name", "a field for a card, ID, password or token")
    } else {
        return None;
    };
    tracing::debug!(target: SCOPE, rule, "field left to user");
    Some(message)
}

/// Why a click or submit needs the user's word, or None for an ordinary one.
pub fn risky_action(role: &str, name: &str, input_type: &str) -> Option<Reason> {
    let submits = input_type == "submit";
    let text = !submits && READABLE.contains(&role) && is_text(name);
    if (submits || CLICKABLE.contains(&role))
        && !text
        && let Some(why) = risky_name(name)
    {
        return Some(why);
    }
    let costs = PRICE.is_match(name) && !PRICE_FILTER.is_match(name);
    if matches!(role, "button" | "menuitem") && (costs || RISKY_BUTTON.is_match(name)) {
        return Some(risky_why(name));
    }
    submits.then(|| {
        tracing::debug!(target: SCOPE, category = "form-submit", role, "click needs user word");
        Reason::Form
    })
}

/// Whether a name is more likely a headline or a subject than what the press does.
fn is_text(name: &str) -> bool {
    let words = name.split_whitespace().count();
    let starts = |rule: &Regex| {
        rule.find(name)
            .is_some_and(|found| name[..found.start()].split_whitespace().count() < 2)
    };
    let acts = PRICE.is_match(name) || starts(&RISKY_LATIN) || starts(&RISKY_OTHER);
    READ_NAME.is_match(name) || (words > MOST_WORDS && !(acts && words <= MOST_WORDS_OF_ACTION))
}

/// Why pressing a button or link of this name needs the user's word, or None when the name says nothing of the kind.
fn risky_name(name: &str) -> Option<Reason> {
    let said = LIST_NAME.replace_all(name, "");
    (RISKY_LATIN.is_match(&said) || RISKY_OTHER.is_match(&said)).then(|| risky_why(name))
}

fn risky_why(name: &str) -> Reason {
    tracing::debug!(target: SCOPE, category = "pays-deletes-sends-posts", "action needs user word");
    Reason::Risky(name.chars().take(40).collect())
}

/// Why an action needs the user's word. The window makes the sentence from it, in the app's language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "name", rename_all = "camelCase")]
pub enum Reason {
    /// It looks like it pays, deletes, sends or posts. Holds the start of the name that says so.
    Risky(String),
    /// It is a form's submit button, and its name says no more.
    Form,
    /// Enter outside a known button or link can submit a form or send a message.
    Enter,
    /// The click lands in another site's frame, which cannot be read.
    Frame,
    /// The button has no name that can be read.
    Unnamed,
    /// Space on something the page does not describe.
    Space,
}

impl Reason {
    /// Whether it is only about sending a form, so a yes for the session does not cover paying or deleting.
    pub fn only_submits(&self) -> bool {
        matches!(self, Self::Form | Self::Enter)
    }
}

/// The same for a click where only its place is known. `pressed` is what the page says is there.
pub fn risky_click(pressed: &Value) -> Option<Reason> {
    let field = |key: &str| pressed.get(key).and_then(Value::as_str).unwrap_or_default();
    if field("kind") == "frame" {
        tracing::debug!(target: SCOPE, category = "unread-frame", "click needs user word");
        return Some(Reason::Frame);
    }
    matches!(field("kind"), "control" | "toggle")
        .then(|| risky_control(pressed))
        .flatten()
}

/// Whether the page describes the field or the button of a form that is only a search.
pub fn is_search(focus: &Value) -> bool {
    focus.get("search").and_then(Value::as_bool) == Some(true)
}

/// Why pressing what the page describes needs the user's word. An icon without a name is judged by what the page calls
/// it, and one that says nothing at all is asked about.
fn risky_control(pressed: &Value) -> Option<Reason> {
    let field = |key: &str| pressed.get(key).and_then(Value::as_str).unwrap_or_default();
    let (name, hint) = (field("name"), field("hint"));
    // Sending a search asks for a page, so only what the button's name says counts.
    let searches = is_search(pressed);
    let input_type = if searches { "" } else { field("inputType") };
    let named = risky_action(field("role"), name, input_type);
    if named.is_some() || !name.is_empty() || field("kind") != "control" {
        return named;
    }
    if BIN_ICON.is_match(hint) {
        return Some(risky_why(hint));
    }
    if field("role") == "link" || !hint.is_empty() {
        return risky_name(hint);
    }
    if searches {
        return None;
    }
    tracing::debug!(target: SCOPE, category = "unnamed-control", "action needs user word");
    Some(Reason::Unnamed)
}

/// Why pressing Enter or Space needs the user's word, or None for an ordinary press. `focus` is what
/// the page says has the focus. On a button or link the press is a click, so it follows the same rule.
pub fn risky_press(key: Activation, focus: &Value) -> Option<Reason> {
    let field = |key: &str| focus.get(key).and_then(Value::as_str).unwrap_or_default();
    let kind = field("kind");
    match (key, kind) {
        (_, "control") | (Activation::Space, "toggle") => risky_control(focus),
        // Space types a character in a field and scrolls the page when nothing has the focus.
        (Activation::Space, "field" | "page") => None,
        (Activation::Enter, _) => {
            let submits = risky_name(field("submits"));
            if submits.is_none() && is_search(focus) {
                return None;
            }
            tracing::debug!(target: SCOPE, category = "form-submit", kind, "press needs user word");
            Some(submits.unwrap_or(Reason::Enter))
        }
        (Activation::Space, _) => {
            tracing::debug!(target: SCOPE, category = "unknown-focus", kind, "press needs user word");
            Some(Reason::Space)
        }
    }
}

/// The origin of an http or https address, as the page reports it, or None for anything else.
pub fn origin_of(url: &str) -> Option<String> {
    let parsed = match Url::parse(url) {
        Ok(parsed) => parsed,
        Err(error) => {
            tracing::debug!(target: SCOPE, error = %error, "swallowed: not a web address");
            return None;
        }
    };
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.origin().ascii_serialization())
}

/// The host of an address alone: what the logs may keep of it.
pub fn host_of(url: &str) -> String {
    match Url::parse(url) {
        Ok(parsed) => parsed.host_str().map(str::to_owned).unwrap_or_default(),
        Err(error) => {
            tracing::debug!(target: SCOPE, error = %error, "swallowed: not a web address, host left blank");
            String::new()
        }
    }
}

/// At most `max` actions in any `window`.
pub struct RateLimit {
    max: usize,
    window: Duration,
    taken: Mutex<VecDeque<Instant>>,
    refusing: AtomicBool,
}

impl RateLimit {
    pub fn new(max: usize, window: Duration) -> Self {
        Self {
            max,
            window,
            taken: Mutex::new(VecDeque::new()),
            refusing: AtomicBool::new(false),
        }
    }

    /// Takes one action from the budget, or returns false when the window is full.
    pub fn take(&self) -> bool {
        let now = Instant::now();
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        while taken
            .front()
            .is_some_and(|at| now.duration_since(*at) >= self.window)
        {
            taken.pop_front();
        }
        if taken.len() >= self.max {
            // One WARN when the window fills, not one per refused action.
            if !self.refusing.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: SCOPE, max = self.max, "rate limit reached");
            }
            return false;
        }
        self.refusing.store(false, Ordering::Relaxed);
        taken.push_back(now);
        true
    }
}

impl Default for RateLimit {
    fn default() -> Self {
        Self::new(60, Duration::from_secs(60))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn card_and_password_fields_are_the_users() {
        assert!(sensitive_field(&json!({"type": "text", "name": "card_number"})).is_some());
        assert!(sensitive_field(&json!({"type": "password"})).is_some());
        assert!(sensitive_field(&json!({"autocomplete": "cc-number"})).is_some());
        assert!(sensitive_field(&json!({"type": "text", "name": "username"})).is_none());
    }

    #[test]
    fn payment_and_send_buttons_need_confirmation() {
        assert!(risky_action("button", "Pay now", "").is_some());
        assert!(risky_action("link", "Delete account", "").is_some());
        assert!(risky_action("textbox", "Pay", "").is_none());
        assert!(risky_action("button", "Save", "").is_none());
        assert!(risky_action("textbox", "", "submit").is_some());
    }

    #[test]
    fn the_window_gets_a_kind_and_the_name_to_make_a_sentence_of() {
        let sent = |reason: Option<Reason>| serde_json::to_value(reason.unwrap()).unwrap();
        let long = format!("Buy {}", "ticket ".repeat(20));
        assert_eq!(
            sent(risky_action("button", "Buy ticket", "submit")),
            json!({"kind": "risky", "name": "Buy ticket"})
        );
        assert_eq!(
            sent(risky_action("button", &long, "submit"))["name"],
            long[..40]
        );
        let pressed = |key: Activation, focus: Value| sent(risky_press(key, &focus));
        for (reason, kind) in [
            (sent(risky_action("button", "Go", "submit")), "form"),
            (
                pressed(Activation::Enter, json!({"kind": "field"})),
                "enter",
            ),
            (sent(risky_click(&json!({"kind": "frame"}))), "frame"),
            (
                sent(risky_click(&json!({"kind": "control", "role": "button"}))),
                "unnamed",
            ),
            (
                pressed(Activation::Space, json!({"kind": "unknown"})),
                "space",
            ),
        ] {
            assert_eq!(reason, json!({"kind": kind}));
        }
    }

    #[test]
    fn a_yes_to_sending_a_form_does_not_cover_paying() {
        let search = risky_action("button", "Search", "submit").unwrap();
        let pay = risky_action("button", "Pay now", "submit").unwrap();
        assert!(search.only_submits());
        assert!(!pay.only_submits());

        let enter = |submits: &str| {
            let focus = json!({"kind": "field", "submits": submits});
            risky_press(Activation::Enter, &focus).unwrap()
        };
        assert!(enter("Search").only_submits());
        assert!(enter("").only_submits());
        assert_eq!(enter("Pay now"), pay);
        assert!(
            risky_press(
                Activation::Space,
                &json!({"kind": "field", "submits": "Pay now"})
            )
            .is_none()
        );
    }

    #[test]
    fn a_plain_search_is_not_asked_about() {
        let enter = |focus: Value| risky_press(Activation::Enter, &focus);
        assert!(enter(json!({"kind": "field", "search": true})).is_none());
        assert!(enter(json!({"kind": "field", "search": true, "submits": "Go"})).is_none());
        assert!(enter(json!({"kind": "field", "submits": "Go"})).is_some());
        assert!(
            enter(json!({"kind": "field", "search": true, "submits": "Pay now"})).is_some(),
            "what the button says still counts"
        );

        let click = |name: &str, hint: &str, search: bool| {
            risky_click(
                &json!({"kind": "control", "role": "button", "inputType": "submit", "name": name, "hint": hint, "search": search}),
            )
        };
        assert!(click("Search", "", true).is_none());
        assert!(click("", "", true).is_none());
        assert!(click("Search", "", false).is_some());
        assert!(click("Delete", "", true).is_some());
        assert!(click("", "trash icon", true).is_some());
    }

    #[test]
    fn a_press_on_a_button_follows_the_click_rule() {
        let button = |name: &str, input: &str| json!({"kind": "control", "role": "button", "name": name, "inputType": input});
        for key in [Activation::Enter, Activation::Space] {
            assert!(risky_press(key, &button("Pay now", "")).is_some());
            assert!(risky_press(key, &button("Continue", "submit")).is_some());
            assert!(risky_press(key, &button("Show more", "")).is_none());
        }
    }

    #[test]
    fn a_click_by_its_place_follows_the_click_rule() {
        let at = |kind: &str, name: &str| {
            risky_click(&json!({"kind": kind, "role": "button", "name": name}))
        };
        assert!(at("control", "Delete").is_some());
        assert!(at("control", "Show more").is_none());
        for name in [
            "Refund $42.00",
            "Add a bag for €35",
            "Switch to annual",
            "Drop table",
            "Terminate instance",
            "Make owner",
            "Complete booking",
            "Roll back",
            "Rotate key",
            "Merge",
        ] {
            assert!(at("control", name).is_some(), "{name}");
            let link = json!({"kind": "control", "role": "link", "name": format!("{name} in the new guide")});
            assert!(risky_click(&link).is_none(), "{name}");
        }
        for name in [
            "Under $50",
            "€50 – €100",
            "Select €120.40",
            "Stop video",
            "Merge cells",
            "Make a copy",
            "Switch to dark mode",
            "Drop files here",
            "Release notes",
            "Block quote",
        ] {
            assert!(at("control", name).is_none(), "{name}");
        }
        for name in [
            "Konto löschen",
            "Jetzt kaufen",
            "削除",
            "购买",
            "삭제",
            "Post",
            "Post comment",
            "POST!",
        ] {
            assert!(at("control", name).is_some(), "{name}");
        }
        for name in ["Blog post 12", "Post 12", "Latest posts", "Older post"] {
            assert!(at("control", name).is_none(), "{name}");
        }
        let icon = |role: &str, hint: &str| {
            risky_click(&json!({"kind": "control", "role": role, "name": "", "hint": hint}))
        };
        assert!(icon("button", "btn fa fa trash").is_some());
        assert!(icon("button", "").is_some());
        assert!(icon("button", "flex p").is_none());
        assert!(icon("button", "icon close").is_none());
        assert!(icon("link", "thumbnail").is_none());
        assert!(icon("link", "delete icon").is_some());
        assert!(at("field", "Delete").is_none());
        assert!(risky_click(&Value::Null).is_none());
        assert!(at("unknown", "Delete").is_none());
        assert!(risky_click(&json!({"kind": "frame"})).is_some());
    }

    #[test]
    fn only_a_name_that_says_what_the_press_does_counts() {
        for name in [
            "Order now",
            "Place your order",
            "Order",
            "Order $12.99",
            "Cancel subscription",
            "Close my account",
            "Deactivate account",
            "Discard draft",
            "Empty trash",
            "Zur Kasse",
            "Cancella",
            "Rimuovi",
            "Überweisen",
            "Quitar",
            "Effacer",
            "Очистить",
            "決済",
            "退会",
            "清空",
            "转账",
            "송금",
            "탈퇴",
            "🗑",
        ] {
            assert!(risky_action("button", name, "").is_some(), "{name}");
        }
        for name in [
            "Order history",
            "Sort order",
            "Your orders",
            "Close",
            "Cancel",
            "Close menu",
            "Trash",
            "+",
            "−",
            "Plan details",
        ] {
            assert!(risky_action("button", name, "").is_none(), "{name}");
        }
        let subject = "Please confirm your email address before Friday";
        for role in ["link", "option", "tab", "area"] {
            assert!(risky_action(role, subject, "").is_none(), "{role}");
            assert!(
                risky_action(role, "Delete my account", "").is_some(),
                "{role}"
            );
        }
        assert!(risky_action("button", subject, "").is_some());
    }

    #[test]
    fn buttons_of_courses_doctors_forums_and_clouds_follow_what_they_do() {
        for name in [
            "Turn in",
            "Drop course",
            "Enroll now",
            "Start exam",
            "Release grades",
            "Accept offer",
            "Sign consent",
            "Book appointment",
            "Request refill",
            "Share my records",
            "Ban for 7 days",
            "Kick",
            "Make moderator",
            "Lock thread",
            "Empty bucket",
            "Make bucket public",
            "Turn off backups",
            "Scale to 0",
            "Restore from backup",
            "Disable deletion protection",
            "Make a payment",
            "Block sender",
            "RSVP yes",
            "Cancel meeting",
            "Check in now",
            "Book this flight",
            "File my return",
            "Schedule payment",
            "Freeze card",
            "Report card stolen",
            "Order new card",
            "Add payee",
            "Set up direct debit",
            "Return item",
            "Redeem points",
        ] {
            assert!(risky_action("button", name, "").is_some(), "{name}");
        }
        for name in [
            "Reject all",
            "Accept",
            "Mute",
            "Stop",
            "Scale to fit",
            "Start",
            "Restore window",
            "Move up",
            "Create",
            "Changes",
            "Sign in",
            "Sign up",
            "Course materials",
            "Report",
            "$0.12 per hour",
            "Cost: $12.40 this month",
            "Delete protection: on",
            "Pay stub help",
            "Rotated view",
            "Drainage map",
            "Rotate left",
            "Allow all",
            "Confirm my choices",
            "Remove background",
            "Payment methods",
            "File",
            "Check in",
            "Change language",
            "Return to shop",
        ] {
            assert!(risky_action("button", name, "").is_none(), "{name}");
        }
        assert!(risky_action("link", "Cancel appointment", "").is_some());
        for name in ["Deploy guide", "Delete my old posts, how?"] {
            assert!(risky_action("link", name, "").is_none(), "{name}");
        }
    }

    #[test]
    fn a_longer_link_that_starts_with_what_it_does_is_asked_about() {
        for name in [
            "Confirm and pay $120.00",
            "Buy now for $12.99",
            "Send money to Ann Lee",
            "Yes, delete my account",
            "Permanently delete this repository now",
            "Place your order now",
            "Да, удалить мой аккаунт",
        ] {
            assert!(risky_action("link", name, "").is_some(), "{name}");
        }
        for name in [
            "How to delete your account",
            "Voters will submit the petition",
            "Paid Grocery Mart $42.10",
            "Delete your old cookies to make the browser faster",
            "Purchase history",
        ] {
            assert!(risky_action("link", name, "").is_none(), "{name}");
        }
        for name in [
            "Squash and merge",
            "Approve payment",
            "Authorize",
            "Factory reset",
            "Force push",
            "Make public",
            "Reply all",
            "Cancel my card",
            "I agree",
        ] {
            assert!(risky_action("button", name, "").is_some(), "{name}");
        }
        for name in [
            "Facebook",
            "Comments",
            "Book a table guide",
            "Reset zoom",
            "Clear filters",
            "Sellers",
        ] {
            assert!(risky_action("button", name, "").is_none(), "{name}");
        }
    }

    #[test]
    fn enter_asks_wherever_it_could_submit() {
        for kind in ["field", "toggle", "page", "unknown"] {
            assert!(
                risky_press(Activation::Enter, &json!({"kind": kind})).is_some(),
                "{kind}"
            );
        }
        assert!(risky_press(Activation::Enter, &Value::Null).is_some());
    }

    #[test]
    fn space_asks_only_where_it_could_press_something_risky() {
        let space = |focus: Value| risky_press(Activation::Space, &focus);
        assert!(space(json!({"kind": "field"})).is_none());
        assert!(space(json!({"kind": "page"})).is_none());
        let toggle = |name: &str| json!({"kind": "toggle", "role": "checkbox", "name": name});
        assert!(space(toggle("Remember me")).is_none());
        assert!(space(toggle("Confirm the order")).is_some());
        assert!(space(json!({"kind": "unknown"})).is_some());
        assert!(space(Value::Null).is_some());
    }

    #[test]
    fn an_ordinary_visit_is_not_asked_about_but_paying_after_it_is() {
        for (role, name) in [
            ("button", "Search"),
            ("checkbox", "In stock"),
            ("option", "Price: low to high"),
            ("button", "Apply filters"),
            ("link", "2"),
            ("link", "Next page"),
            ("button", "Load more"),
            ("button", "Accept all"),
            ("button", "Reject all"),
            ("button", "Tout refuser"),
            ("button", "Alle akzeptieren"),
            ("button", "Aceptar todo"),
            ("link", "Log in"),
            ("button", "Sign in"),
            ("button", "Continue"),
            ("button", "Add to cart"),
        ] {
            assert!(risky_action(role, name, "").is_none(), "{name}");
        }
        for name in ["Pay now", "Delete my reviews", "Send message"] {
            assert!(risky_action("button", name, "").is_some(), "{name}");
        }
    }

    #[test]
    fn rate_limit_stops_at_the_budget() {
        let limit = RateLimit::new(2, Duration::from_secs(60));
        assert!(limit.take());
        assert!(limit.take());
        assert!(!limit.take());
    }

    #[test]
    fn origins_and_hosts_drop_paths_and_queries() {
        assert_eq!(
            origin_of("https://a.test:8443/x?token=1").as_deref(),
            Some("https://a.test:8443")
        );
        assert_eq!(origin_of("about:blank"), None);
        assert_eq!(host_of("https://a.test/x?q=1"), "a.test");
    }
}
