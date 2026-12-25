//! The models a recipe can be read by.
//!
//! Which there are changes without the app: each provider is asked for its
//! list, with the account's key for it, and what a scan needs decides
//! which of them are offered. Until a provider has answered, the models
//! this version was made with are. The list a provider last gave is kept
//! on the device, sealed like everything else, and holds until another one
//! has been read: a provider that cannot be reached takes nothing away.
//!
//! Anthropic says of each model what it can do. OpenAI does not, so there
//! the model's name has to say it: see [`openai_reads`].

use super::key_field;
use crate::client::Response;
use crate::Replica;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// As many as a page of the list holds: all of them.
const ANTHROPIC_MODELS: &str = "https://api.anthropic.com/v1/models?limit=1000";
const OPENAI_MODELS: &str = "https://api.openai.com/v1/models";
const VERSION: &str = "2026-10-21";
/// Lets a model that declines be stood in for by another, and has the list
/// say which models have one.
pub(super) const FALLBACK: &str = "server-side-fallback-2026-07-01";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub name: String,
    pub value: String,
}

impl Header {
    pub(super) fn new(name: &str, value: &str) -> Header {
        Header { name: name.into(), value: value.into() }
    }
}

/// Who a model is asked of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Anthropic,
    OpenAi,
}

impl Provider {
    const ALL: [Provider; 2] = [Provider::Anthropic, Provider::OpenAi];

    /// The provider of a model, by the model's id.
    pub fn of(model: &str) -> Provider {
        if model.starts_with("gpt-") {
            Provider::OpenAi
        } else {
            Provider::Anthropic
        }
    }

    /// Where the provider's list is kept on the device.
    fn list_name(self) -> &'static str {
        match self {
            Provider::Anthropic => "recipemodels:anthropic",
            Provider::OpenAi => "recipemodels:openai",
        }
    }
}

/// A model a recipe can be read by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    /// What the provider knows it by.
    pub id: String,
    /// What it is called.
    pub name: String,
    /// Whether another model can take over what this one declines.
    pub(super) stand_in: bool,
}

/// The list a provider last gave, as it is kept on the device.
#[derive(Serialize, Deserialize)]
struct Kept {
    models: Vec<Model>,
    /// Which key it was given for: see [`mark`].
    asked_with: String,
    /// The models that cannot be used with that key: those the provider
    /// says so of, and those known here that its list was without.
    gone: Vec<Model>,
}

/// What to ask a provider for its models: a GET of `url` with these
/// headers. It holds the account's key and is for that address alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListRequest {
    pub url: String,
    pub headers: Vec<Header>,
    /// Which question it is, counted since the app was opened: an answer
    /// to an earlier one does not replace that to a later one. Not sent.
    pub number: u64,
}

/// What reads until a model is chosen.
pub(super) const DEFAULT: &str = "claude-opus-5-5";
/// The models this version was made with, by provider. A provider's first
/// is the one to begin with, for as long as the provider has it.
const BUILT_IN: [(&str, &str, bool); 5] = [
    ("claude-opus-5-5", "Claude Opus 5.5", true),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5", true),
    ("claude-haiku-5-5", "Claude Haiku 5.5", false),
    ("gpt-5.4-mini", "GPT-5.4 mini", false),
    ("gpt-5.4", "GPT-5.4", false),
];

pub(super) fn built_in(provider: Provider) -> Vec<Model> {
    let theirs = BUILT_IN.iter().filter(|(id, _, _)| Provider::of(id) == provider);
    theirs.map(|(id, name, stand_in)| Model { id: (*id).into(), name: (*name).into(), stand_in: *stand_in }).collect()
}

/// Tells one key from another without holding it.
fn mark(key: &str) -> String {
    crate::crypto::encode(&Sha256::digest(key.as_bytes()))
}

/// What every request to Anthropic says. A request from a web page is
/// taken only when it says that it is meant to come from one.
pub(super) fn anthropic_headers(key: &str, browser: bool) -> Vec<Header> {
    let mut headers = vec![Header::new("x-api-key", key), Header::new("anthropic-version", VERSION)];
    if browser {
        headers.push(Header::new("anthropic-dangerous-direct-browser-access", "true"));
    }
    headers
}

fn list_request(provider: Provider, key: &str, browser: bool, number: u64) -> ListRequest {
    match provider {
        Provider::Anthropic => {
            let mut headers = anthropic_headers(key, browser);
            headers.push(Header::new("anthropic-beta", FALLBACK));
            ListRequest { url: ANTHROPIC_MODELS.into(), headers, number }
        }
        Provider::OpenAi => ListRequest {
            url: OPENAI_MODELS.into(),
            headers: vec![Header::new("authorization", &format!("Bearer {key}"))],
            number,
        },
    }
}

/// What a Claude model has to be capable of to take everything
/// [`super::scan::request`] sends. The version of web fetch a link is read
/// with came with the models that think adaptively, and the list has no
/// word of its own for it.
const NEEDED: [&str; 4] = ["image_input", "structured_outputs", "effort/medium", "thinking/types/adaptive"];

/// Whether Anthropic says of a model that it is capable of something, or
/// that it is not; nothing where it does not say.
fn capable(entry: &Value, what: &str) -> Option<bool> {
    entry.pointer(&format!("/capabilities/{what}/supported"))?.as_bool()
}

/// A Claude model, if it can read recipes.
fn anthropic_model(entry: &Value) -> Option<Model> {
    let reads = NEEDED.iter().all(|what| capable(entry, what) == Some(true));
    let id = entry["id"].as_str().filter(|id| Provider::of(id) == Provider::Anthropic && !id.is_empty())?;
    if !reads {
        return None;
    }
    let name = entry["display_name"].as_str().map(str::trim).filter(|name| !name.is_empty()).unwrap_or(id);
    let stand_in = entry["allowed_fallback_models"].as_array().is_some_and(|models| !models.is_empty());
    Some(Model { id: id.into(), name: name.into(), stand_in })
}

/// What a kind of OpenAI model is called that does not take what a scan
/// sends: a picture, and a form for the answer, with little thought.
const NOT_FOR_READING: [&str; 11] =
    ["audio", "chat", "codex", "cyber", "image", "instruct", "pro", "realtime", "search", "transcribe", "tts"];

/// What an OpenAI model is called, if it can read recipes; "GPT-6.2 Sol"
/// for "gpt-6.2-sol". OpenAI's list says nothing of what a model can do.
/// Its general models are "gpt-", a version and at most one word for the
/// size, and since version 5 all of them read pictures, answer in a form
/// and search the web. Longer names are dated copies of a model that is
/// listed by its short one, or made for something else.
fn openai_reads(id: &str) -> Option<String> {
    let mut parts = id.strip_prefix("gpt-")?.split('-');
    let (version, size, more) = (parts.next()?, parts.next(), parts.next());
    let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
    let number = |text: &str| text.bytes().all(|b| b.is_ascii_digit()).then(|| text.parse::<u32>().ok()).flatten();
    if more.is_some() || number(major)? < 5 || number(minor).is_none() {
        return None;
    }
    let Some(size) = size else { return Some(format!("GPT-{version}")) };
    if size.is_empty() || !size.bytes().all(|b| b.is_ascii_lowercase()) || NOT_FOR_READING.contains(&size) {
        return None;
    }
    // As OpenAI writes them: "mini" and "nano", but "Sol" and "Terra".
    let size = match size {
        "mini" | "nano" => size.to_string(),
        _ => size[..1].to_uppercase() + &size[1..],
    };
    Some(format!("GPT-{version} {size}"))
}

/// An OpenAI model, if it can read recipes.
fn openai_model(entry: &Value) -> Option<Model> {
    let id = entry["id"].as_str()?;
    Some(Model { id: id.into(), name: openai_reads(id)?, stand_in: false })
}

/// What a provider's list says.
struct Listed {
    /// The models that can read recipes, in its order.
    models: Vec<Model>,
    /// The ids of the others that are there: what is not known to fit is
    /// not gone.
    others: Vec<String>,
    /// The ids of those the provider says are retired or cannot do it.
    refused: Vec<String>,
}

/// Reads a provider's answer; nothing when it is no whole list.
fn read_list(provider: Provider, response: &Response, now: i64) -> Option<Listed> {
    // Any other success, such as 206, is not the whole list.
    if response.status != 200 {
        return None;
    }
    let answer: Value = serde_json::from_str(&response.body).ok()?;
    // Of a part of the list, what is missing would look retired.
    if answer["has_more"] == true {
        return None;
    }
    // As the list writes a date: "2026-12-24".
    let today = crate::export::iso(now);
    let today = today.get(..10)?;
    let refuses = |entry: &Value| match provider {
        Provider::Anthropic => {
            entry["lifecycle"] == "retired" || NEEDED.iter().any(|what| capable(entry, what) == Some(false))
        }
        Provider::OpenAi => entry["shutdown_date"].as_str().is_some_and(|date| date < today),
    };
    let read = match provider {
        Provider::Anthropic => anthropic_model,
        Provider::OpenAi => openai_model,
    };
    let mut listed = Listed { models: vec![], others: vec![], refused: vec![] };
    for entry in answer["data"].as_array()? {
        // An entry that names no model may stand for any of them.
        let id = entry["id"].as_str().filter(|id| !id.is_empty())?.to_string();
        if refuses(entry) {
            listed.refused.push(id);
        } else if let Some(model) = read(entry) {
            listed.models.push(model);
        } else {
            listed.others.push(id);
        }
    }
    Some(listed)
}

impl Replica {
    fn kept_models(&self, provider: Provider) -> Option<Kept> {
        self.local(provider.list_name()).and_then(|kept| Kept::deserialize(kept).ok())
    }

    fn models_of(&self, provider: Provider) -> Vec<Model> {
        self.kept_models(provider).map_or_else(|| built_in(provider), |kept| kept.models)
    }

    /// The models a recipe can be read by, grouped by provider: those each
    /// provider last said it has.
    pub fn recipe_models(&self) -> Vec<Model> {
        Provider::ALL.into_iter().flat_map(|provider| self.models_of(provider)).collect()
    }

    /// The model to begin with when a provider is chosen. Where it has none
    /// to offer that is one it no longer has, to stand for the provider: its
    /// key can still be seen and replaced.
    pub fn default_recipe_model(&self, provider: Provider) -> String {
        let (known, there) = (built_in(provider), self.models_of(provider));
        let usual = known.iter().find(|model| there.iter().any(|one| one.id == model.id));
        usual.or(there.first()).unwrap_or(&known[0]).id.clone()
    }

    /// What a model is called, as the settings or an answer name it: that
    /// may be a dated copy of one that is known, or one that is gone. The
    /// id itself where nothing more is known.
    pub fn recipe_model_name(&self, id: &str) -> String {
        let mut known = self.recipe_models();
        known.extend(
            Provider::ALL.into_iter().filter_map(|provider| self.kept_models(provider)).flat_map(|kept| kept.gone),
        );
        known.extend(Provider::ALL.into_iter().flat_map(built_in));
        let is =
            |model: &&Model| id == model.id || id.strip_prefix(&model.id).is_some_and(|end| end.starts_with("-20"));
        known.iter().find(is).map(|model| model.name.clone()).or_else(|| openai_reads(id)).unwrap_or_else(|| id.into())
    }

    /// Whether a model can be used, as far as this device knows. It cannot
    /// when the provider's list, asked for with the key in use, says so or
    /// was without it. A model this device never heard of can: it was chosen
    /// on another, and may be newer than the list that is kept here.
    pub(super) fn recipe_model_available(&self, model: &str) -> bool {
        let provider = Provider::of(model);
        let key = self.recipe_setting(key_field(provider));
        let kept = self.kept_models(provider);
        !kept.is_some_and(|kept| kept.gone.iter().any(|gone| gone.id == model) && kept.asked_with == mark(&key))
    }

    /// What to send to hear which models there are now: a request to each
    /// provider there is a key for, with that provider's key alone.
    /// `browser` says that a web page sends it.
    pub fn recipe_model_requests(&mut self, browser: bool) -> Vec<ListRequest> {
        self.models_asked += 1;
        let number = self.models_asked;
        let keys = Provider::ALL.into_iter().map(|provider| (provider, self.recipe_setting(key_field(provider))));
        keys.filter(|(_, key)| !key.is_empty())
            .map(|(provider, key)| list_request(provider, &key, browser, number))
            .collect()
    }

    /// Keeps the list in a provider's answer to one of
    /// [`Replica::recipe_model_requests`]. Says whether that changed
    /// anything: an answer that is no list changes nothing, and neither
    /// does one for a key that is no longer the one in use, or one that a
    /// later answer has overtaken.
    pub fn take_recipe_models(&mut self, request: &ListRequest, response: &Response, now: i64) -> bool {
        let asked = |provider: &Provider| {
            let key = self.recipe_setting(key_field(*provider));
            let same = |browser| list_request(*provider, &key, browser, request.number) == *request;
            (!key.is_empty() && (same(true) || same(false))).then(|| (*provider, mark(&key)))
        };
        let Some((provider, asked_with)) = Provider::ALL.iter().find_map(asked) else { return false };
        if self.models_answered.get(provider.list_name()).is_some_and(|last| *last > request.number) {
            return false;
        }
        let Some(Listed { models, others, refused }) = read_list(provider, response, now) else { return false };
        // A list that has nothing to offer has to say why: that it refuses
        // some, or is without all that are offered now. One that still has
        // them, or is empty, says more of the answer than of the models.
        let offered = self.models_of(provider);
        let without = !others.is_empty() && !offered.iter().any(|model| others.contains(&model.id));
        if models.is_empty() && refused.is_empty() && !without {
            return false;
        }
        self.models_answered.insert(provider.list_name(), request.number);
        // What is known here and not in a whole list is gone, chosen or not:
        // a sync may bring it back from a device that has not heard.
        let mut known = refused;
        known.push(self.recipe_model());
        known.extend(built_in(provider).into_iter().map(|model| model.id));
        let before = self.kept_models(provider).into_iter().flat_map(|kept| [kept.models, kept.gone]).flatten();
        known.extend(before.map(|model| model.id));
        known.retain(|id| Provider::of(id) == provider && !others.contains(id));
        known.retain(|id| !models.iter().any(|model| model.id == *id));
        known.sort();
        known.dedup();
        // By the name it had: no list says it any more.
        let gone = known.into_iter().map(|id| Model { name: self.recipe_model_name(&id), id, stand_in: false });
        let gone = gone.collect();
        self.set_local(provider.list_name(), json!(Kept { models, asked_with, gone }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::Key;
    use crate::recipes::scan::Scan;
    use crate::recipes::{Origin, ScanStep};

    const NOW: i64 = 1_798_070_400_000; // 2026-12-24
    const CLAUDE_KEY: &str = "sk-ant-test-1234";
    const OPENAI_KEY: &str = "sk-proj-test-5678";
    const KEY: Key = [7; 32];

    fn replica() -> Replica {
        let mut replica = Replica::new(KEY);
        replica.set_recipe_key(CLAUDE_KEY, 1).unwrap();
        replica
    }

    /// With a key for both, and Claude chosen.
    fn with_both() -> Replica {
        let mut replica = replica();
        replica.set_recipe_model("gpt-5.4", 1).unwrap();
        replica.set_recipe_key(OPENAI_KEY, 1).unwrap();
        replica.set_recipe_model("claude-opus-5-5", 2).unwrap();
        replica
    }

    /// The same device after a restart, from what it stored.
    fn restarted(replica: &mut Replica) -> Replica {
        let stored = replica.drain_persist().unwrap();
        let records = stored.iter().filter_map(|op| Some((op.key.as_str(), op.value.as_deref()?)));
        Replica::load(KEY, records).unwrap()
    }

    fn claude(id: &str, name: &str) -> Value {
        let yes = json!({ "supported": true });
        json!({
            "type": "model", "id": id, "display_name": name, "lifecycle": "active",
            "capabilities": {
                "image_input": yes, "structured_outputs": yes,
                "effort": { "supported": true, "medium": yes },
                "thinking": { "supported": true, "types": { "adaptive": yes } },
            },
            "allowed_fallback_models": null,
        })
    }

    fn list(models: Vec<Value>) -> Response {
        Response { status: 200, body: json!({ "data": models, "has_more": false }).to_string() }
    }

    fn openai_list(ids: &[&str]) -> Response {
        list(ids.iter().map(|id| json!({ "id": id, "object": "model", "shutdown_date": null })).collect())
    }

    fn request(replica: &mut Replica, provider: Provider) -> ListRequest {
        let of = |request: &ListRequest| request.url.contains("anthropic") == (provider == Provider::Anthropic);
        replica.recipe_model_requests(true).into_iter().find(of).unwrap()
    }

    fn take(replica: &mut Replica, provider: Provider, response: &Response) -> bool {
        let request = request(replica, provider);
        replica.take_recipe_models(&request, response, NOW)
    }

    fn ids(replica: &Replica) -> Vec<String> {
        replica.recipe_models().into_iter().map(|model| model.id).collect()
    }

    fn scan() -> Scan {
        Scan { source: Origin::Text, pictures: vec![], text: "Lentil soup".into() }
    }

    #[test]
    fn each_provider_is_asked_with_its_own_key_alone() {
        assert!(Replica::new(KEY).recipe_model_requests(true).is_empty());
        let [asked] = replica().recipe_model_requests(false).try_into().unwrap();
        assert_eq!(asked.url, "https://api.anthropic.com/v1/models?limit=1000");
        let header = |request: &ListRequest, name: &str| {
            request.headers.iter().find(|header| header.name == name).map(|header| header.value.clone())
        };
        assert_eq!(header(&asked, "x-api-key").as_deref(), Some(CLAUDE_KEY));
        assert_eq!(header(&asked, "anthropic-version").as_deref(), Some(VERSION));
        assert_eq!(header(&asked, "anthropic-beta").as_deref(), Some(FALLBACK));
        assert_eq!(header(&asked, "anthropic-dangerous-direct-browser-access"), None);

        let [anthropic, openai] = with_both().recipe_model_requests(true).try_into().unwrap();
        assert_eq!(header(&anthropic, "anthropic-dangerous-direct-browser-access").as_deref(), Some("true"));
        assert!(!format!("{anthropic:?}").contains(OPENAI_KEY));
        assert_eq!(openai.url, "https://api.openai.com/v1/models");
        assert_eq!(openai.headers, [Header::new("authorization", &format!("Bearer {OPENAI_KEY}"))]);
    }

    #[test]
    fn a_new_model_is_offered_and_can_be_chosen() {
        let mut replica = with_both();
        assert!(replica.set_recipe_model("claude-opus-6", 3).is_err());
        let mut newer = claude("claude-opus-6", "Claude Opus 6");
        newer["allowed_fallback_models"] = json!(["claude-opus-5-5"]);
        let answer = list(vec![newer, claude("claude-opus-5-5", "Claude Opus 5.5")]);
        assert!(take(&mut replica, Provider::Anthropic, &answer));
        // The other provider's stay as they were.
        assert_eq!(ids(&replica), ["claude-opus-6", "claude-opus-5-5", "gpt-5.4-mini", "gpt-5.4"]);
        // The same list again is nothing new.
        assert!(!take(&mut replica, Provider::Anthropic, &answer));

        replica.set_recipe_model("claude-opus-6", 4).unwrap();
        let settings = replica.recipe_settings();
        assert_eq!((settings.model.as_str(), settings.model_available), ("claude-opus-6", true));
        assert_eq!(replica.recipe_model_name("claude-opus-6"), "Claude Opus 6");
        // What a model declines is handed to another where the provider says there is one.
        let body = |replica: &Replica| -> Value {
            serde_json::from_str(&replica.scan_request(&scan(), true).unwrap().body).unwrap()
        };
        assert_eq!(
            (&body(&replica)["model"], &body(&replica)["fallbacks"]),
            (&json!("claude-opus-6"), &json!("default"))
        );
        replica.set_recipe_model("claude-opus-5-5", 5).unwrap();
        assert_eq!(body(&replica)["fallbacks"], Value::Null);

        assert!(take(&mut replica, Provider::OpenAi, &openai_list(&["gpt-6.2-sol", "gpt-5.4"])));
        assert_eq!(ids(&replica), ["claude-opus-6", "claude-opus-5-5", "gpt-6.2-sol", "gpt-5.4"]);
        replica.set_recipe_model("gpt-6.2-sol", 6).unwrap();
        assert_eq!(body(&replica)["model"], "gpt-6.2-sol");
    }

    #[test]
    fn a_model_that_is_gone_is_not_offered_and_never_replaced_by_itself() {
        let mut replica = replica();
        let six = claude("claude-opus-6", "Claude Opus 6");
        let sonnet = claude("claude-sonnet-5-5", "Claude Sonnet 5.5");
        take(&mut replica, Provider::Anthropic, &list(vec![six.clone(), sonnet.clone()]));
        replica.set_recipe_model("claude-opus-6", 3).unwrap();

        assert!(take(&mut replica, Provider::Anthropic, &list(vec![sonnet.clone()])));
        for replica in [&restarted(&mut replica), &replica] {
            assert!(!ids(replica).contains(&"claude-opus-6".to_string()));
            let settings = replica.recipe_settings();
            assert_eq!((settings.model.as_str(), settings.model_available), ("claude-opus-6", false));
            assert!(settings.has_key);
            // It is still called what it was, and nothing is sent.
            assert_eq!(replica.recipe_model_name("claude-opus-6"), "Claude Opus 6");
            let refused = replica.scan_request(&scan(), true).unwrap_err().to_string();
            assert!(refused.contains("Claude Opus 6 is no longer available. Choose another model"), "{refused}");
        }
        assert!(replica.set_recipe_model("claude-opus-6", 4).is_err());

        // It is back, or another is chosen: both do.
        take(&mut replica, Provider::Anthropic, &list(vec![six, sonnet.clone()]));
        assert!(replica.recipe_settings().model_available);
        take(&mut replica, Provider::Anthropic, &list(vec![sonnet]));
        assert!(!replica.recipe_settings().model_available);
        replica.set_recipe_model("claude-sonnet-5-5", 5).unwrap();
        assert!(replica.recipe_settings().model_available);
        assert!(replica.scan_request(&scan(), true).is_ok());
    }

    #[test]
    fn a_failed_refresh_changes_nothing() {
        let mut replica = replica();
        take(&mut replica, Provider::Anthropic, &list(vec![claude("claude-opus-6", "Claude Opus 6")]));
        replica.set_recipe_model("claude-opus-6", 3).unwrap();
        replica.drain_persist().unwrap();
        let before = replica.recipe_models();

        let other = claude("claude-haiku-6", "Claude Haiku 6");
        let good = list(vec![other.clone()]).body;
        let answer = |status, body: &str| Response { status, body: body.into() };
        let mut unsaid = claude("claude-opus-6", "Claude Opus 6");
        unsaid["capabilities"] = Value::Null;
        for failed in [
            answer(0, ""),
            answer(401, r#"{"type":"error","error":{"type":"authentication_error"}}"#),
            answer(429, &good),
            answer(500, &good),
            answer(200, "<html>Sign in to this network</html>"),
            answer(200, "{}"),
            answer(200, r#"{"data":null}"#),
            list(vec![]),
            // A part of the list, and one that has the model but no word of what any can do.
            answer(200, &json!({ "data": [other], "has_more": true }).to_string()),
            list(vec![unsaid]),
        ] {
            assert!(!take(&mut replica, Provider::Anthropic, &failed), "{failed:?}");
            assert_eq!(replica.recipe_models(), before);
            let settings = replica.recipe_settings();
            assert_eq!((settings.model.as_str(), settings.model_available), ("claude-opus-6", true));
        }
        assert!(replica.drain_persist().unwrap().is_empty());
        assert!(replica.scan_request(&scan(), true).is_ok());
    }

    #[test]
    fn an_answer_for_another_key_is_not_taken() {
        let mut replica = replica();
        let (asked, answer) =
            (request(&mut replica, Provider::Anthropic), list(vec![claude("claude-haiku-5-5", "Claude Haiku 5.5")]));
        // The key was replaced, or forgotten, while the provider was asked.
        for key in ["sk-ant-test-other", ""] {
            replica.set_recipe_key(key, 3).unwrap();
            assert!(!replica.take_recipe_models(&asked, &answer, NOW));
        }
        // Nor is one that was asked of somebody else.
        replica.set_recipe_key(CLAUDE_KEY, 4).unwrap();
        let elsewhere = ListRequest { url: "https://example.com/v1/models".into(), ..asked.clone() };
        assert!(!replica.take_recipe_models(&elsewhere, &answer, NOW));

        // What one key cannot use, another may.
        replica.set_recipe_model("claude-opus-5-5", 4).unwrap();
        assert!(replica.take_recipe_models(&asked, &answer, NOW));
        assert!(!replica.recipe_settings().model_available);
        replica.set_recipe_key("sk-ant-test-other", 5).unwrap();
        assert!(replica.recipe_settings().model_available);
    }

    #[test]
    fn a_model_chosen_on_another_device_is_used_before_this_one_has_heard_of_it() {
        let mut replica = replica();
        take(&mut replica, Provider::Anthropic, &list(vec![claude("claude-opus-5-5", "Claude Opus 5.5")]));
        // As a sync brings it, from a device whose list is newer.
        replica.set_recipe_setting("model", "claude-opus-6", 3).unwrap();
        let settings = replica.recipe_settings();
        assert_eq!((settings.model.as_str(), settings.model_available), ("claude-opus-6", true));
        let request = replica.scan_request(&scan(), true).unwrap();
        assert!(request.body.contains("claude-opus-6"));
        // Asked again, the provider says whether it is there.
        assert!(take(&mut replica, Provider::Anthropic, &list(vec![claude("claude-opus-5-5", "Claude Opus 5.5")])));
        assert!(!replica.recipe_settings().model_available);
    }

    #[test]
    fn a_chosen_model_that_is_listed_is_not_gone() {
        // Listed, but without word of what it can do: not offered, and still used.
        let mut replica = with_both();
        let mut unsaid = claude("claude-opus-5-5", "Claude Opus 5.5");
        unsaid["capabilities"] = Value::Null;
        let sonnet = claude("claude-sonnet-5-5", "Claude Sonnet 5.5");
        assert!(take(&mut replica, Provider::Anthropic, &list(vec![unsaid.clone(), sonnet.clone()])));
        assert!(!ids(&replica).contains(&"claude-opus-5-5".to_string()));
        assert!(replica.recipe_settings().model_available);
        assert!(replica.scan_request(&scan(), true).is_ok());
        // Listed as retired, it is gone.
        unsaid["lifecycle"] = "retired".into();
        take(&mut replica, Provider::Anthropic, &list(vec![unsaid, sonnet]));
        assert!(!replica.recipe_settings().model_available);

        // One that a newer version of the app, on another device, could choose.
        replica.set_recipe_setting("model", "gpt-5.4-pro", 5).unwrap();
        assert!(take(&mut replica, Provider::OpenAi, &openai_list(&["gpt-5.4-pro", "gpt-5.4"])));
        assert!(replica.recipe_settings().model_available);
        take(&mut replica, Provider::OpenAi, &openai_list(&["gpt-5.4"]));
        assert!(!replica.recipe_settings().model_available);
    }

    #[test]
    fn the_default_is_not_replaced_by_itself_either() {
        assert_eq!(BUILT_IN[0].0, DEFAULT);
        let mut replica = replica();
        let there = ["claude-opus-6", "claude-sonnet-5-5"].map(|id| claude(id, id));
        take(&mut replica, Provider::Anthropic, &list(there.to_vec()));
        let settings = replica.recipe_settings();
        assert_eq!((settings.model.as_str(), settings.model_available), (DEFAULT, false));
        assert!(replica.scan_request(&scan(), true).is_err());
        // Whoever chooses a provider begins with one that is there.
        assert_eq!(replica.default_recipe_model(Provider::Anthropic), "claude-sonnet-5-5");
        take(&mut replica, Provider::Anthropic, &list(there[..1].to_vec()));
        assert_eq!(replica.default_recipe_model(Provider::Anthropic), "claude-opus-6");
        assert_eq!(replica.default_recipe_model(Provider::OpenAi), "gpt-5.4-mini");
    }

    fn chosen(replica: &Replica) -> (String, bool) {
        let settings = replica.recipe_settings();
        (settings.model, settings.model_available)
    }

    fn retired(id: &str, name: &str) -> Value {
        let mut model = claude(id, name);
        model["lifecycle"] = "retired".into();
        model
    }

    #[test]
    fn the_last_model_can_be_retired_too() {
        let mut replica = with_both();
        let opus = claude("claude-opus-5-5", "Claude Opus 5.5");
        take(&mut replica, Provider::Anthropic, &list(vec![opus]));
        let answer = list(vec![retired("claude-opus-5-5", "Claude Opus 5.5")]);
        assert!(take(&mut replica, Provider::Anthropic, &answer));
        assert_eq!(ids(&replica), ["gpt-5.4-mini", "gpt-5.4"]);
        assert_eq!(chosen(&replica), ("claude-opus-5-5".into(), false));
        assert!(replica.scan_request(&scan(), true).is_err());
        assert!(replica.set_recipe_model("claude-sonnet-5-5", 3).is_err());

        // The provider can still be turned to, for its key, and one that is new brings its models back.
        replica.set_recipe_model("gpt-5.4", 4).unwrap();
        let begins = replica.default_recipe_model(Provider::Anthropic);
        replica.set_recipe_model(&begins, 5).unwrap();
        assert_eq!(chosen(&replica), (begins, false));
        assert!(replica.recipe_settings().has_key);
        replica.set_recipe_key("sk-ant-test-other", 6).unwrap();
        assert!(take(&mut replica, Provider::Anthropic, &list(vec![claude("claude-opus-5-5", "Claude Opus 5.5")])));
        assert_eq!(chosen(&replica), ("claude-opus-5-5".into(), true));
    }

    #[test]
    fn the_last_model_can_leave_the_list_too() {
        let mut replica = with_both();
        replica.set_recipe_model("gpt-5.4-mini", 3).unwrap();
        take(&mut replica, Provider::OpenAi, &openai_list(&["gpt-5.4-mini", "text-embedding-3-large"]));
        // The key lost it: the list is whole, and has nothing that reads.
        assert!(take(&mut replica, Provider::OpenAi, &openai_list(&["text-embedding-3-large"])));
        for replica in [&restarted(&mut replica), &replica] {
            assert!(!ids(replica).iter().any(|id| id.starts_with("gpt-")));
            assert_eq!(chosen(replica), ("gpt-5.4-mini".into(), false));
            assert!(replica.scan_request(&scan(), true).is_err());
        }
        // An empty list still says nothing, and the model can come back.
        assert!(!take(&mut replica, Provider::OpenAi, &openai_list(&[])));
        assert!(take(&mut replica, Provider::OpenAi, &openai_list(&["gpt-5.4-mini"])));
        assert_eq!(chosen(&replica), ("gpt-5.4-mini".into(), true));

        // The same of Claude, where what is left is a model of which nothing is said.
        replica.set_recipe_model("claude-opus-5-5", 4).unwrap();
        let mut unsaid = claude("claude-unsaid", "Claude Unsaid");
        unsaid["capabilities"] = Value::Null;
        assert!(take(&mut replica, Provider::Anthropic, &list(vec![unsaid])));
        assert_eq!(ids(&replica), ["gpt-5.4-mini"]);
        assert_eq!(chosen(&replica), ("claude-opus-5-5".into(), false));
    }

    #[test]
    fn a_chosen_model_that_cannot_do_a_scan_is_not_sent_one() {
        for lacking in ["image_input", "structured_outputs", "effort/medium", "thinking/types/adaptive"] {
            let mut replica = with_both();
            let mut opus = claude("claude-opus-5-5", "Claude Opus 5.5");
            *opus.pointer_mut(&format!("/capabilities/{lacking}/supported")).unwrap() = false.into();
            let sonnet = claude("claude-sonnet-5-5", "Claude Sonnet 5.5");
            take(&mut replica, Provider::Anthropic, &list(vec![sonnet, opus]));
            assert_eq!(chosen(&replica), ("claude-opus-5-5".into(), false), "{lacking}");
            assert!(replica.scan_request(&scan(), true).is_err());
        }
    }

    #[test]
    fn a_list_that_is_not_whole_is_not_taken() {
        let mut replica = with_both();
        replica.set_recipe_model("gpt-5.4-mini", 3).unwrap();
        let before = replica.recipe_models();
        let mut partial = openai_list(&["gpt-5.4"]);
        partial.status = 206;
        let broken = [Value::Null, json!({}), json!({ "id": 7 }), json!({ "id": "" }), json!("gpt-5.4-mini")];
        let broken = broken.map(|entry| list(vec![json!({ "id": "gpt-5.4" }), entry]));
        for answer in broken.into_iter().chain([partial]) {
            assert!(!take(&mut replica, Provider::OpenAi, &answer), "{answer:?}");
            assert_eq!(replica.recipe_models(), before);
            assert_eq!(chosen(&replica), ("gpt-5.4-mini".into(), true));
        }
    }

    #[test]
    fn an_older_answer_does_not_replace_a_newer_one() {
        let mut replica = with_both();
        let first = request(&mut replica, Provider::OpenAi);
        let second = request(&mut replica, Provider::OpenAi);
        assert!(replica.take_recipe_models(&second, &openai_list(&["gpt-5.5", "gpt-5.4"]), NOW));
        replica.set_recipe_model("gpt-5.5", 3).unwrap();
        assert!(!replica.take_recipe_models(&first, &openai_list(&["gpt-5.4"]), NOW));
        assert!(ids(&replica).contains(&"gpt-5.5".to_string()));
        assert_eq!(chosen(&replica), ("gpt-5.5".into(), true));
        // One that failed overtakes nothing, and each provider has its own order.
        let (older, newer) = (request(&mut replica, Provider::OpenAi), request(&mut replica, Provider::OpenAi));
        assert!(!replica.take_recipe_models(&newer, &Response { status: 500, body: String::new() }, NOW));
        assert!(replica.take_recipe_models(&older, &openai_list(&["gpt-6", "gpt-5.5"]), NOW));
        assert!(take(&mut replica, Provider::Anthropic, &list(vec![claude("claude-opus-6", "Claude Opus 6")])));
    }

    #[test]
    fn a_sync_does_not_bring_a_retired_model_back() {
        let mut replica = with_both();
        replica.set_recipe_model("claude-sonnet-5-5", 3).unwrap();
        let sonnet = claude("claude-sonnet-5-5", "Claude Sonnet 5.5");
        let answer = list(vec![sonnet, retired("claude-opus-5-5", "Claude Opus 5.5")]);
        take(&mut replica, Provider::Anthropic, &answer);
        // As a sync brings it, from a device whose list is older.
        replica.set_recipe_setting("model", "claude-opus-5-5", 4).unwrap();
        take(&mut replica, Provider::Anthropic, &Response { status: 0, body: String::new() });
        assert_eq!(chosen(&replica), ("claude-opus-5-5".into(), false));
        assert!(replica.scan_request(&scan(), true).is_err());
    }

    #[test]
    fn a_sync_does_not_bring_a_model_back_that_left_the_list() {
        let mut replica = with_both();
        replica.set_recipe_model("claude-sonnet-5-5", 3).unwrap();
        // Anthropic leaves a retired model out of its list, and does not say so of it.
        take(&mut replica, Provider::Anthropic, &list(vec![claude("claude-sonnet-5-5", "Claude Sonnet 5.5")]));
        replica.set_recipe_setting("model", "claude-opus-5-5", 4).unwrap();
        assert_eq!(chosen(&replica), ("claude-opus-5-5".into(), false));
        assert_eq!(chosen(&restarted(&mut replica)), ("claude-opus-5-5".into(), false));
        // Nor does it matter how many lists ago that was; back in one, it can be used again.
        take(&mut replica, Provider::Anthropic, &list(vec![claude("claude-haiku-5-5", "Claude Haiku 5.5")]));
        replica.set_recipe_setting("model", "claude-sonnet-5-5", 5).unwrap();
        assert_eq!(chosen(&replica), ("claude-sonnet-5-5".into(), false));
        replica.set_recipe_setting("model", "claude-opus-5-5", 6).unwrap();
        assert_eq!(chosen(&replica), ("claude-opus-5-5".into(), false));
        take(&mut replica, Provider::Anthropic, &list(vec![claude("claude-opus-5-5", "Claude Opus 5.5")]));
        assert_eq!(chosen(&replica), ("claude-opus-5-5".into(), true));
    }

    #[test]
    fn the_list_stays_on_the_device_and_is_sealed() {
        let mut replica = replica();
        let unsent = replica.unsent();
        replica.drain_persist().unwrap();
        take(&mut replica, Provider::Anthropic, &list(vec![claude("claude-opus-6", "Claude Opus 6")]));
        assert_eq!(replica.unsent(), unsent);
        assert!(!replica.export_recipes_json().contains("claude-opus-6"));
        let [stored] = replica.drain_persist().unwrap().try_into().unwrap();
        assert!(stored.key.starts_with("local:"));
        let sealed = stored.value.unwrap();
        for word in ["claude-opus-6", CLAUDE_KEY, &mark(CLAUDE_KEY)] {
            assert!(!sealed.contains(word));
        }
        let again = Replica::load(KEY, [(stored.key.as_str(), sealed.as_str())]).unwrap();
        assert_eq!(again.recipe_models()[0].name, "Claude Opus 6");
    }

    #[test]
    fn only_claude_models_that_take_a_scan_are_offered() {
        let mut models = vec![claude("claude-fits", " Claude Fits ")];
        for lacking in ["/image_input", "/structured_outputs", "/effort/medium", "/thinking/types/adaptive"] {
            let mut model = claude("claude-lacks", "Claude Lacks");
            *model.pointer_mut(&format!("/capabilities{lacking}/supported")).unwrap() = false.into();
            models.push(model);
        }
        let mut retired = claude("claude-retired", "Claude Retired");
        retired["lifecycle"] = "retired".into();
        let mut deprecated = claude("claude-deprecated", "");
        deprecated["lifecycle"] = "deprecated".into();
        models.extend([retired, deprecated, claude("gpt-7", "Not Claude")]);
        let read = read_list(Provider::Anthropic, &list(models), NOW).unwrap().models;
        let read: Vec<_> = read.iter().map(|model| (model.id.as_str(), model.name.as_str())).collect();
        // A deprecated one still answers. Without a name, its id does.
        assert_eq!(read, [("claude-fits", "Claude Fits"), ("claude-deprecated", "claude-deprecated")]);
    }

    #[test]
    fn openai_models_are_told_by_their_names() {
        let offered = [
            ("gpt-6.2-sol", "GPT-6.2 Sol"),
            ("gpt-6-luna", "GPT-6 Luna"),
            ("gpt-5.5", "GPT-5.5"),
            ("gpt-5.4-mini", "GPT-5.4 mini"),
            ("gpt-5.4-nano", "GPT-5.4 nano"),
            ("gpt-10", "GPT-10"),
        ];
        let other = [
            "gpt-4.1",
            "gpt-4o",
            "gpt-4o-mini",
            "gpt-3.5-turbo",
            "gpt-5.4-pro",
            "gpt-5.3-codex",
            "gpt-5.5-cyber",
            "gpt-5.4-2026-03-05",
            "gpt-5.4-mini-2026-03-17",
            "gpt-5-chat-latest",
            "gpt-5-search-api",
            "gpt-image-2",
            "gpt-realtime-2",
            "gpt-audio",
            "gpt-",
            "gpt-5.",
            "gpt-5.x",
            "gpt-5-",
            "gpt--mini",
            "gpt-5.4.1",
            "o3",
            "text-embedding-3-large",
            "claude-opus-5-5",
            "gpt-99999999999",
        ];
        let all: Vec<&str> = other.iter().copied().chain(offered.map(|(id, _)| id)).collect();
        let read = read_list(Provider::OpenAi, &openai_list(&all), NOW).unwrap().models;
        let read: Vec<_> = read.iter().map(|model| (model.id.as_str(), model.name.as_str())).collect();
        assert_eq!(read, offered);
        // The names this version was made with are the names it makes.
        for model in built_in(Provider::OpenAi) {
            assert_eq!(openai_reads(&model.id), Some(model.name));
        }
    }

    #[test]
    fn an_openai_model_goes_when_it_is_shut_down() {
        let model = |id: &str, date: &str| json!({ "id": id, "shutdown_date": date });
        let answer =
            list(vec![model("gpt-5.1", "2026-12-23"), model("gpt-5.2", "2027-06-01"), json!({ "id": "gpt-5.5" })]);
        let read = read_list(Provider::OpenAi, &answer, NOW).unwrap().models;
        assert_eq!(read.iter().map(|model| model.id.as_str()).collect::<Vec<_>>(), ["gpt-5.2", "gpt-5.5"]);
    }

    #[test]
    fn a_model_is_called_by_its_name() {
        let mut replica = with_both();
        for (id, name) in [
            ("claude-opus-5-5", "Claude Opus 5.5"),
            ("gpt-5.4-mini-2026-03-17", "GPT-5.4 mini"),
            ("gpt-5.4-2026-03-05", "GPT-5.4"),
            ("gpt-6.2-sol", "GPT-6.2 Sol"),
            ("claude-unheard-of", "claude-unheard-of"),
            ("", ""),
        ] {
            assert_eq!(replica.recipe_model_name(id), name);
        }
        // One this version was made with keeps its name when it is gone.
        take(&mut replica, Provider::Anthropic, &list(vec![claude("claude-opus-6", "Claude Opus 6")]));
        assert_eq!(replica.recipe_model_name("claude-haiku-5-5"), "Claude Haiku 5.5");
    }

    #[test]
    fn what_a_refreshed_model_answers_is_read() {
        let mut replica = replica();
        take(&mut replica, Provider::Anthropic, &list(vec![claude("claude-opus-6", "Claude Opus 6")]));
        replica.set_recipe_model("claude-opus-6", 3).unwrap();
        let request = replica.scan_request(&scan(), true).unwrap();
        let written = json!({
            "found": true, "problem": "", "title": "Lentil soup", "source": "", "servings": 4, "prep_minutes": 10,
            "cook_minutes": 25, "ingredients": [], "steps": ["Boil."], "notes": "", "tags": [],
            "nutrition": { "kcal": 0, "protein_g": 0, "carbs_g": 0, "fat_g": 0 }, "unclear": [],
        });
        let body = json!({
            "model": "claude-opus-6", "stop_reason": "end_turn",
            "content": [{ "type": "text", "text": written.to_string() }],
        });
        let answer = Response { status: 200, body: body.to_string() };
        let ScanStep::Done(scanned) = crate::recipes::read_scan(&request, &answer).unwrap() else { panic!("not read") };
        assert_eq!((scanned.typed.title.as_str(), scanned.model.as_str()), ("Lentil soup", "claude-opus-6"));
    }
}
