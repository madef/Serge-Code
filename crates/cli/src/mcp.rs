//! How the connectors are shown in a terminal.

use serde_json::Value;
use serge_code_core::i18n::Lang;

fn both(lang: Lang, fr: &'static str, en: &'static str) -> &'static str {
    crate::commands::pick(lang, (fr, en))
}

/// One line for a connector: its name, its address, how it is.
pub fn line(lang: Lang, connector: &Value) -> String {
    let text = |key: &str| connector[key].as_str().unwrap_or("");
    let tools = connector["tools"].as_array().map(Vec::len).unwrap_or(0);
    let state = match text("state") {
        "ready" => format!("{tools} {}", both(lang, "outils", "tools")),
        "sign_in" => both(lang, "connexion à faire : /mcp signin", "sign-in needed: /mcp signin").to_string(),
        "off" => both(lang, "éteint", "off").to_string(),
        _ => format!("{} {}", both(lang, "erreur :", "error:"), text("error")),
    };
    let confirm = match text("confirm") {
        "always" => both(lang, "demande avant chaque outil", "asks before every tool"),
        "never" => both(lang, "ne demande jamais", "never asks"),
        _ => both(lang, "demande avant ce qui modifie", "asks before what changes something"),
    };
    format!("{} · {} · {state} · {confirm}", text("name"), text("url"))
}

/// The tools of a connector, one per line.
pub fn tools(lang: Lang, connector: &Value) -> Vec<String> {
    connector["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|tool| {
            let mark = if tool["trusted"] == true {
                both(lang, "sans question", "never asked")
            } else if tool["read_only"] == true {
                both(lang, "lecture", "reads")
            } else {
                both(lang, "modifie", "changes")
            };
            format!("  {} ({mark}) · {}", tool["name"].as_str().unwrap_or(""), tool["description"].as_str().unwrap_or(""))
        })
        .collect()
}

/// What to do with the page a sign-in opens.
pub fn sign_in(lang: Lang, reply: &Value) -> Vec<String> {
    let local = reply["redirect"].as_str().unwrap_or("").starts_with("http://127.0.0.1") || reply["redirect"].as_str().unwrap_or("").starts_with("http://localhost");
    let mut lines = vec![both(lang, "Ouvre cette page dans un navigateur et connecte-toi :", "Open this page in a browser and sign in:").to_string(), reply["url"].as_str().unwrap_or("").to_string()];
    lines.push(
        if local {
            both(
                lang,
                "Sur cette machine, la connexion se termine toute seule. Depuis un autre appareil, le navigateur finit sur une page qui ne s'ouvre pas : copie son adresse et donne-la avec /mcp finish ADRESSE.",
                "On this machine, signing in ends by itself. From another device, the browser ends on a page that does not open: copy its address and give it with /mcp finish ADDRESS.",
            )
        } else {
            both(lang, "Quand le navigateur revient, donne l'adresse où il est arrivé avec /mcp finish ADRESSE.", "When the browser comes back, give the address it arrived at with /mcp finish ADDRESS.")
        }
        .to_string(),
    );
    lines
}

pub const HELP: (&str, &str) = (
    "/mcp · /mcp add NOM ADRESSE · /mcp signin NOM · /mcp finish ADRESSE · /mcp token NOM · /mcp tools NOM · /mcp confirm NOM writes|always|never · /mcp trust|untrust NOM OUTIL · /mcp on|off NOM · /mcp refresh NOM · /mcp signout NOM · /mcp remove NOM",
    "/mcp · /mcp add NAME ADDRESS · /mcp signin NAME · /mcp finish ADDRESS · /mcp token NAME · /mcp tools NAME · /mcp confirm NAME writes|always|never · /mcp trust|untrust NAME TOOL · /mcp on|off NAME · /mcp refresh NAME · /mcp signout NAME · /mcp remove NAME",
);
