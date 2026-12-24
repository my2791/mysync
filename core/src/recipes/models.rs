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
    /// The chosen model, where the list was without it.
    missing: Option<Model>,
}

/// What to ask a provider for its models: a GET of `url` with these
/// headers. It holds the account's key and is for that address alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListRequest {
    pub url: String,
    pub headers: Vec<Header>,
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

fn list_request(provider: Provider, key: &str, browser: bool) -> ListRequest {
    match provider {
        Provider::Anthropic => {
            let mut headers = anthropic_headers(key, browser);
            headers.push(Header::new("anthropic-beta", FALLBACK));
            ListRequest { url: ANTHROPIC_MODELS.into(), headers }
        }
        Provider::OpenAi => ListRequest {
            url: OPENAI_MODELS.into(),
            headers: vec![Header::new("authorization", &format!("Bearer {key}"))],
        },
    }
}

/// A Claude model, if it takes everything [`super::scan::request`] sends.
fn anthropic_model(entry: &Value) -> Option<Model> {
    let can = |what: &str| entry.pointer(&format!("/capabilities/{what}/supported")) == Some(&Value::Bool(true));
    // The version of web fetch a link is read with came with the models
    // that think adaptively, and the list has no word of its own for it.
    let reads = ["image_input", "structured_outputs", "effort/medium", "thinking/types/adaptive"].into_iter().all(can);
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
    /// The ids of all that are there, also of those that are not offered:
    /// what is not known to fit is not gone.
    there: Vec<String>,
}

/// Reads a provider's answer; nothing when it is no whole list, or one of
/// which nothing could be used: that says more of the answer than of the
/// models.
fn read_list(provider: Provider, response: &Response, now: i64) -> Option<Listed> {
    if !(200..300).contains(&response.status) {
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
    let gone = |entry: &Value| match provider {
        Provider::Anthropic => entry["lifecycle"] == "retired",
        Provider::OpenAi => entry["shutdown_date"].as_str().is_some_and(|date| date < today),
    };
    let entries: Vec<&Value> = answer["data"].as_array()?.iter().filter(|entry| !gone(entry)).collect();
    let read = match provider {
        Provider::Anthropic => anthropic_model,
        Provider::OpenAi => openai_model,
    };
    let models: Vec<Model> = entries.iter().filter_map(|entry| read(entry)).collect();
    let there = entries.iter().filter_map(|entry| Some(entry["id"].as_str()?.to_string())).collect();
    (!models.is_empty()).then_some(Listed { models, there })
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

    /// The model to begin with when a provider is chosen.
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
        known.extend(Provider::ALL.into_iter().filter_map(|provider| self.kept_models(provider)?.missing));
        known.extend(Provider::ALL.into_iter().flat_map(built_in));
        let is =
            |model: &&Model| id == model.id || id.strip_prefix(&model.id).is_some_and(|end| end.starts_with("-20"));
        known.iter().find(is).map(|model| model.name.clone()).or_else(|| openai_reads(id)).unwrap_or_else(|| id.into())
    }

    /// Whether a model can be used, as far as this device knows. It cannot
    /// when it was the chosen one and the provider's list, asked for with
    /// the key in use, was without it. A model that was chosen since, on
    /// another device, may be newer than the list that is kept here.
    pub(super) fn recipe_model_available(&self, model: &str) -> bool {
        let provider = Provider::of(model);
        let key = self.recipe_setting(key_field(provider));
        let kept = self.kept_models(provider);
        !kept.is_some_and(|kept| kept.missing.is_some_and(|gone| gone.id == model) && kept.asked_with == mark(&key))
    }

    /// What to send to hear which models there are now: a request to each
    /// provider there is a key for, with that provider's key alone.
    /// `browser` says that a web page sends it.
    pub fn recipe_model_requests(&self, browser: bool) -> Vec<ListRequest> {
        let keys = Provider::ALL.into_iter().map(|provider| (provider, self.recipe_setting(key_field(provider))));
        keys.filter(|(_, key)| !key.is_empty()).map(|(provider, key)| list_request(provider, &key, browser)).collect()
    }

    /// Keeps the list in a provider's answer to one of
    /// [`Replica::recipe_model_requests`]. Says whether that changed
    /// anything: an answer that is no list changes nothing, and neither
    /// does one for a key that is no longer the one in use.
    pub fn take_recipe_models(&mut self, request: &ListRequest, response: &Response, now: i64) -> bool {
        let asked = |provider: &Provider| {
            let key = self.recipe_setting(key_field(*provider));
            let same = |browser| list_request(*provider, &key, browser) == *request;
            (!key.is_empty() && (same(true) || same(false))).then(|| (*provider, mark(&key)))
        };
        let Some((provider, asked_with)) = Provider::ALL.iter().find_map(asked) else { return false };
        let Some(Listed { models, there }) = read_list(provider, response, now) else { return false };
        let chosen = self.recipe_model();
        let there = Provider::of(&chosen) != provider || there.contains(&chosen);
        // By the name it had: no list says it any more.
        let missing = (!there).then(|| Model { name: self.recipe_model_name(&chosen), id: chosen, stand_in: false });
        self.set_local(provider.list_name(), json!(Kept { models, asked_with, missing }))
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

    fn request(replica: &Replica, provider: Provider) -> ListRequest {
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
        let mut unfit = other.clone();
        unfit["capabilities"] = Value::Null;
        for failed in [
            answer(0, ""),
            answer(401, r#"{"type":"error","error":{"type":"authentication_error"}}"#),
            answer(429, &good),
            answer(500, &good),
            answer(200, "<html>Sign in to this network</html>"),
            answer(200, "{}"),
            answer(200, r#"{"data":null}"#),
            list(vec![]),
            // A part of the list, and one of which nothing can be used.
            answer(200, &json!({ "data": [other], "has_more": true }).to_string()),
            list(vec![unfit]),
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
            (request(&replica, Provider::Anthropic), list(vec![claude("claude-haiku-5-5", "Claude Haiku 5.5")]));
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
        models.extend([retired, deprecated, claude("gpt-7", "Not Claude"), json!({ "id": 7 }), Value::Null]);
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
