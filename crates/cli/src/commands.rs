//! The commands of the console: their names, what they take and what they
//! do, in one place. The help, the menu that opens while typing and the
//! hint under the input line are all read from here.

use serge_code_core::i18n::Lang;
use std::path::Path;

/// A text in French and in English.
type Both = (&'static str, &'static str);

pub struct Command {
    pub name: &'static str,
    /// What follows the name, as shown in the help.
    pub usage: &'static str,
    pub about: Both,
    pub subs: &'static [Sub],
}

/// One thing a command accepts after its name: a sub-command or an option.
pub struct Sub {
    pub name: &'static str,
    pub usage: &'static str,
    pub about: Both,
}

pub fn pick(lang: Lang, text: Both) -> &'static str {
    match lang {
        Lang::Fr => text.0,
        Lang::En => text.1,
    }
}

const LISTEN: &[Sub] = &[
    Sub { name: "--bind", usage: "IP", about: ("adresse d'écoute : 127.0.0.1 (cette machine) ou 0.0.0.0 (ses réseaux)", "address to listen on: 127.0.0.1 (this machine) or 0.0.0.0 (its networks)") },
    Sub { name: "--port", usage: "N", about: ("port d'écoute", "port to listen on") },
];

pub const COMMANDS: &[Command] = &[
    Command { name: "new", usage: "", about: ("commence une nouvelle session au prochain message", "starts a new session with the next message"), subs: &[] },
    Command { name: "sessions", usage: "", about: ("choisir une session à reprendre", "pick a session to resume"), subs: &[] },
    Command { name: "load", usage: "N", about: ("ouvre la session numéro N de la liste", "opens session number N of the list"), subs: &[] },
    Command { name: "remove", usage: "", about: ("supprime la session courante, après confirmation", "deletes the current session, after confirmation"), subs: &[] },
    Command { name: "go", usage: "", about: ("lance le travail sur les messages en attente", "starts the work on the queued messages"), subs: &[] },
    Command { name: "unqueue", usage: "N", about: ("retire le message en attente numéro N", "removes queued message number N"), subs: &[] },
    Command { name: "stop", usage: "", about: ("interrompt le travail en cours (Échap aussi)", "interrupts the work in progress (Esc too)"), subs: &[] },
    Command {
        name: "mode",
        usage: "[plan|auto]",
        about: ("change de mode de travail", "changes the working mode"),
        subs: &[
            Sub { name: "plan", usage: "", about: ("lit et propose, n'écrit rien, ne lance rien", "reads and proposes, writes nothing, runs nothing") },
            Sub { name: "auto", usage: "", about: ("travaille librement dans les dossiers autorisés", "works freely in the authorized folders") },
        ],
    },
    Command { name: "test", usage: "", about: ("lance les tests du projet, sans modèle ; la première fois, un modèle les trouve et les note dans le projet", "runs the tests of the project, without a model; the first time, a model finds them and writes them in the project"), subs: &[] },
    Command { name: "cost", usage: "", about: ("coût de la session", "cost of the session") , subs: &[] },
    Command { name: "usage", usage: "", about: ("coût de la session (comme /cost)", "cost of the session (same as /cost)"), subs: &[] },
    Command { name: "notifications", usage: "", about: ("ce qui s'est passé dans les sessions : en choisir une l'ouvre", "what happened in the sessions: picking one opens it"), subs: &[] },
    Command {
        name: "watch",
        usage: "[cancel N]",
        about: ("ce que les sessions attendent pour reprendre seules", "what the sessions wait for to go on by themselves"),
        subs: &[Sub { name: "cancel", usage: "N", about: ("abandonne l'attente numéro N de la liste", "gives up watch number N of the list") }],
    },
    Command {
        name: "report",
        usage: "[N|all] [QUESTION]",
        about: ("un rapporteur relit le dernier échange et raconte qui a fait quoi, et ce que ça a coûté", "a reporter reads the last exchange and tells who did what, and what it cost"),
        subs: &[
            Sub { name: "all", usage: "[QUESTION]", about: ("relit tous les échanges de la session", "reads every exchange of the session") },
            Sub { name: "2", usage: "[QUESTION]", about: ("relit les deux derniers échanges et les compare", "reads the last two exchanges and compares them") },
        ],
    },
    Command { name: "copy", usage: "", about: ("copie la dernière réponse, ou le dernier rapport, dans le presse-papiers", "copies the last answer, or the last report, to the clipboard"), subs: &[] },
    Command { name: "diff", usage: "", about: ("changements de la session", "changes made by the session"), subs: &[] },
    Command { name: "worktree", usage: "", about: ("passe la session dans un worktree à elle, sur sa propre branche", "moves the session into a worktree of its own, on its own branch"), subs: &[] },
    Command { name: "commit", usage: "[INSTRUCTIONS]", about: ("prépare et fait un commit (skill)", "prepares and makes a commit (skill)"), subs: &[] },
    Command { name: "mr", usage: "[INSTRUCTIONS]", about: ("ouvre une demande de fusion (skill)", "opens a merge request (skill)"), subs: &[] },
    Command { name: "skills", usage: "", about: ("liste les skills ; /nom-du-skill en lance un", "lists the skills; /skill-name starts one"), subs: &[] },
    Command { name: "projects", usage: "", about: ("choisir un projet parmi les dossiers autorisés", "pick a project among the authorized folders"), subs: &[] },
    Command { name: "cd", usage: "PATH", about: ("change le dossier où la prochaine session travaillera", "changes the folder the next session will work in"), subs: &[] },
    Command { name: "folders", usage: "", about: ("liste les dossiers autorisés", "lists the authorized folders"), subs: &[] },
    Command { name: "authorize", usage: "[PATH]", about: ("autorise un dossier et ses sous-dossiers (par défaut : le dossier courant)", "authorizes a folder and its sub-folders (default: the current folder)"), subs: &[] },
    Command {
        name: "model",
        usage: "[ROLE PROVIDER/MODEL [EFFORT]] [--project|--global]",
        about: ("modèle et effort de chaque rôle, pour cette session", "model and effort of each role, for this session"),
        subs: &[
            Sub { name: "lead", usage: "PROVIDER/MODEL [EFFORT]", about: ("chef d'équipe : comprend, découpe, vérifie", "lead: understands, splits, checks") },
            Sub { name: "developer", usage: "PROVIDER/MODEL [EFFORT]", about: ("développeur : écrit le code", "developer: writes the code") },
            Sub { name: "reviewer", usage: "PROVIDER/MODEL [EFFORT]", about: ("relecteur : relit le travail", "reviewer: reads the work again") },
            Sub { name: "integrator", usage: "PROVIDER/MODEL [EFFORT]", about: ("intégrateur : regarde les captures", "integrator: looks at the screenshots") },
            Sub { name: "solo", usage: "PROVIDER/MODEL [EFFORT]", about: ("modèle seul, quand l'équipe est désactivée", "single model, when the team is off") },
            Sub { name: "--project", usage: "", about: ("enregistre le choix pour le projet", "records the choice for the project") },
            Sub { name: "--global", usage: "", about: ("enregistre le choix pour tout", "records the choice for everything") },
        ],
    },
    Command { name: "models", usage: "PROVIDER [1,3,5|all]", about: ("modèles d'un fournisseur ; avec des numéros, ceux qu'on garde", "models of a provider; with numbers, the ones kept"), subs: &[] },
    Command {
        name: "providers",
        usage: "[remove NAME]",
        about: ("fournisseurs de modèles configurés", "configured model providers"),
        subs: &[Sub { name: "key", usage: "NAME", about: ("remplace la clé d'un fournisseur", "replaces the key of a provider") }, Sub { name: "remove", usage: "NAME", about: ("retire un fournisseur", "removes a provider") }, Sub { name: "add", usage: "", about: ("explique comment en ajouter un", "explains how to add one") }],
    },
    Command {
        name: "mcp",
        usage: "[add NAME ADDRESS | signin NAME | …]",
        about: ("connecteurs : serveurs MCP dont le chef reçoit les outils", "connectors: MCP servers whose tools the lead is given"),
        subs: &[
            Sub { name: "add", usage: "NAME ADDRESS", about: ("ajoute un connecteur et liste ses outils", "adds a connector and lists its tools") },
            Sub { name: "signin", usage: "NAME", about: ("se connecter au serveur par un navigateur", "sign in to the server with a browser") },
            Sub { name: "finish", usage: "ADDRESS", about: ("termine la connexion avec l'adresse où le navigateur est arrivé", "ends the sign-in with the address the browser arrived at") },
            Sub { name: "token", usage: "NAME", about: ("donne un jeton au lieu de se connecter", "gives a token instead of signing in") },
            Sub { name: "tools", usage: "NAME", about: ("les outils du connecteur", "the tools of the connector") },
            Sub { name: "confirm", usage: "NAME writes|always|never", about: ("quand l'accord est demandé avant un outil", "when agreement is asked before a tool") },
            Sub { name: "trust", usage: "NAME TOOL", about: ("ne plus demander pour cet outil", "no longer ask for this tool") },
            Sub { name: "untrust", usage: "NAME TOOL", about: ("redemander pour cet outil", "ask again for this tool") },
            Sub { name: "on", usage: "NAME", about: ("remet le connecteur en service", "puts the connector back in use") },
            Sub { name: "off", usage: "NAME", about: ("éteint le connecteur sans l'oublier", "turns the connector off without forgetting it") },
            Sub { name: "refresh", usage: "NAME", about: ("relit la liste de ses outils", "lists its tools again") },
            Sub { name: "signout", usage: "NAME", about: ("oublie la connexion", "forgets the sign-in") },
            Sub { name: "remove", usage: "NAME", about: ("retire le connecteur", "removes the connector") },
        ],
    },
    Command {
        name: "site",
        usage: "[--bind IP] [--port N] [--public-url URL]",
        about: ("site de suivi : où il est ; avec options, le déplacer ou le publier", "follow-up site: where it is; with options, move or publish it"),
        subs: &[
            LISTEN[0],
            LISTEN[1],
            Sub { name: "--public-url", usage: "URL", about: ("adresse sous laquelle un tunnel le publie", "address a tunnel publishes it at") },
        ],
    },
    Command { name: "captures", usage: "", about: ("prend maintenant une version des captures des pages du projet", "takes a version of the screenshots of the project's pages now"), subs: &[] },
    Command {
        name: "remote",
        usage: "[open|pair|revoke|close]",
        about: ("accès distant à cette machine : état, ouvrir, associer un appareil", "remote access to this machine: state, open, pair a device"),
        subs: &[
            Sub { name: "pair", usage: "[NAME]", about: ("donne un jeton pour associer un appareil (ouvre le port si besoin)", "gives a token to pair one device (opens the port if needed)") },
            Sub { name: "open", usage: "[--bind IP] [--port N] [--address URL]", about: ("ouvre le port ; les options sont retenues", "opens the port; the options are remembered") },
            Sub { name: "revoke", usage: "NAME", about: ("oublie un appareil, après confirmation", "forgets a device, after confirmation") },
            Sub { name: "close", usage: "", about: ("ferme le port et coupe tous les appareils, après confirmation", "closes the port and drops every device, after confirmation") },
            Sub { name: "status", usage: "", about: ("port, empreinte de cet hôte, appareils", "port, fingerprint of this host, devices") },
        ],
    },
    Command { name: "connect", usage: "ADDRESS [TOKEN]", about: ("relie cet écran à un Serge Code distant", "attaches this screen to a remote Serge Code"), subs: &[] },
    Command { name: "help", usage: "", about: ("cette liste", "this list"), subs: &[] },
    Command { name: "quit", usage: "", about: ("quitte l'écran ; le service continue", "leaves this screen; the service keeps running"), subs: &[] },
];

const REMOTE_OPEN: &[Sub] = &[LISTEN[0], LISTEN[1], Sub { name: "--address", usage: "URL", about: ("adresse à donner aux appareils quand un tunnel est devant", "address to give devices when a tunnel stands in front") }];
const ADDRESSES: &[Sub] = &[
    Sub { name: "0.0.0.0", usage: "", about: ("tous les réseaux de cette machine", "every network of this machine") },
    Sub { name: "127.0.0.1", usage: "", about: ("cette machine seulement", "this machine only") },
];

impl Clone for Sub {
    fn clone(&self) -> Self {
        *self
    }
}
impl Copy for Sub {}

pub fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.name == name)
}

/// The help: every command with what it takes and what it does.
pub fn help(lang: Lang) -> Vec<String> {
    use crate::tui::HELP;
    let width = 28;
    let mut lines: Vec<String> = Vec::new();
    for command in COMMANDS {
        let left = format!("/{} {}", command.name, command.usage);
        // What does not fit the first column gets a line of its own.
        if left.trim_end().chars().count() > width {
            lines.push(format!("{HELP}  {}", left.trim_end()));
            lines.push(format!("{HELP}  {:<width$}  {}", "", pick(lang, command.about)));
        } else {
            lines.push(format!("{HELP}  {:<width$}  {}", left.trim_end(), pick(lang, command.about)));
        }
    }
    lines.push(String::new());
    for (left, about) in [
        ("@path", ("dans un message : joint ce fichier (image, PDF, texte…)", "in a message: attaches that file (image, PDF, text…)")),
        ("Enter", ("envoie ; Alt+Entrée va à la ligne", "sends; Alt+Enter breaks the line")),
        ("Esc", ("ferme un menu, ou interrompt le travail", "closes a menu, or interrupts the work")),
        ("PgUp PgDn", ("font défiler la conversation, comme la molette", "scroll the conversation, like the wheel")),
        ("Shift + mouse", ("sélectionne du texte à copier ; /copy copie la dernière réponse", "selects text to copy; /copy copies the last answer")),
        ("Ctrl-C", ("efface la ligne, interrompt, puis quitte", "clears the line, interrupts, then leaves")),
    ] {
        lines.push(format!("{HELP}  {left:<width$}  {}", pick(lang, about)));
    }
    lines
}

/// One line of the menu that opens while typing.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    /// What replaces the word being typed.
    pub insert: String,
    pub label: String,
    pub about: String,
}

/// The menu for the text before the cursor: where the word being typed
/// starts, and what it can become.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Menu {
    pub from: usize,
    pub choices: Vec<Choice>,
}

fn choice(sub: &Sub, lang: Lang) -> Choice {
    let label = if sub.usage.is_empty() { sub.name.to_string() } else { format!("{} {}", sub.name, sub.usage) };
    Choice { insert: format!("{} ", sub.name), label, about: pick(lang, sub.about).to_string() }
}

/// What may follow, given the words already typed after the command.
fn following(command: &Command, words: &[&str]) -> &'static [Sub] {
    let last = words.last().copied().unwrap_or("");
    if last == "--bind" {
        return ADDRESSES;
    }
    if matches!(last, "--port" | "--address" | "--public-url") {
        return &[];
    }
    match (command.name, words.first().copied()) {
        ("remote", Some("open")) => REMOTE_OPEN,
        ("remote", Some(_)) => &[],
        ("mode" | "providers" | "mcp", Some(_)) => &[],
        // After a role comes a model, which only the service knows.
        ("model", Some(_)) if words.len() == 1 => &[],
        ("model", Some(_)) => &command.subs[5..],
        ("model", None) => &command.subs[..5],
        _ => command.subs,
    }
}

/// The menu for a line being typed: commands after `/`, what a command
/// takes after its name, files after `@`. `skills` are the skills of the
/// folder (name, description); `base` is where relative paths start.
pub fn menu(lang: Lang, skills: &[(String, String)], line: &str, base: &Path) -> Menu {
    let from = line.rfind(char::is_whitespace).map(|at| at + 1).unwrap_or(0);
    let typed = &line[from..];
    if let Some(partial) = typed.strip_prefix('@') {
        return Menu { from, choices: files(base, partial) };
    }
    let Some(rest) = line.strip_prefix('/') else {
        return Menu::default();
    };
    if from == 0 {
        let wanted = &typed[1..];
        let mut choices: Vec<Choice> = COMMANDS
            .iter()
            .filter(|c| c.name.starts_with(wanted))
            .map(|c| Choice { insert: format!("/{} ", c.name), label: if c.usage.is_empty() { format!("/{}", c.name) } else { format!("/{} {}", c.name, c.usage) }, about: pick(lang, c.about).to_string() })
            .collect();
        choices.extend(skills.iter().filter(|(name, _)| name.starts_with(wanted) && find(name).is_none()).map(|(name, about)| Choice {
            insert: format!("/{name} "),
            label: format!("/{name}"),
            about: about.chars().take(90).collect(),
        }));
        return Menu { from, choices };
    }
    let mut words = rest[..from - 1].split_whitespace();
    let Some(command) = words.next().and_then(find) else {
        return Menu::default();
    };
    let words: Vec<&str> = words.collect();
    let choices = following(command, &words).iter().filter(|sub| sub.name.starts_with(typed) && !words.contains(&sub.name)).map(|sub| choice(sub, lang)).collect();
    Menu { from, choices }
}

/// The line shown under the input while a command is being typed: what it
/// takes, and what it does.
pub fn hint(lang: Lang, line: &str) -> Option<String> {
    let mut words = line.strip_prefix('/')?.split_whitespace();
    let command = find(words.next()?)?;
    let join = |parts: &[&str], about: Both| format!("/{} — {}", parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" "), pick(lang, about));
    match words.next().and_then(|word| command.subs.iter().find(|s| s.name == word && !s.name.starts_with("--"))) {
        Some(sub) => Some(join(&[command.name, sub.name, sub.usage], sub.about)),
        None => Some(join(&[command.name, command.usage], command.about)),
    }
}

/// The files and folders a path being typed after `@` can become: folders
/// first, hidden ones only when the name starts with a dot.
fn files(base: &Path, partial: &str) -> Vec<Choice> {
    let (folder, prefix) = match partial.rfind('/') {
        Some(at) => (&partial[..=at], &partial[at + 1..]),
        None => ("", partial),
    };
    let dir = match folder.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default().join(rest),
        None if folder.starts_with('/') => std::path::PathBuf::from(folder),
        None => base.join(folder),
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let wanted = prefix.to_lowercase();
    let mut found: Vec<(bool, String)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            let hidden = name.starts_with('.');
            let matches = name.to_lowercase().starts_with(&wanted) && (!hidden || prefix.starts_with('.'));
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false) || entry.path().is_dir();
            // What tools leave behind is never what one wants to attach.
            let noise = is_dir && matches!(name.as_str(), "target" | "node_modules" | "__pycache__");
            (matches && !noise).then_some((is_dir, name))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
    found
        .into_iter()
        .take(200)
        .map(|(is_dir, name)| {
            let tail = if is_dir { "/" } else { " " };
            Choice { insert: format!("@{folder}{name}{tail}"), label: format!("{name}{}", if is_dir { "/" } else { "" }), about: String::new() }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(lang: Lang, line: &str) -> Vec<String> {
        let skills = vec![("review-diff".to_string(), "Reads the diff again.".to_string())];
        menu(lang, &skills, line, Path::new("/nonexistent")).choices.into_iter().map(|c| c.insert.trim().to_string()).collect()
    }

    #[test]
    fn the_menu_proposes_commands_then_what_they_take() {
        assert_eq!(labels(Lang::Fr, "/rem"), vec!["/remove", "/remote"]);
        assert_eq!(labels(Lang::En, "/rev"), vec!["/review-diff"]);
        assert_eq!(labels(Lang::Fr, "/remote "), vec!["pair", "open", "revoke", "close", "status"]);
        assert_eq!(labels(Lang::Fr, "/remote o"), vec!["open"]);
        assert_eq!(labels(Lang::Fr, "/remote open --"), vec!["--bind", "--port", "--address"]);
        // An option already given is not proposed again, and an address follows --bind.
        assert_eq!(labels(Lang::Fr, "/remote open --bind 0.0.0.0 --"), vec!["--port", "--address"]);
        assert_eq!(labels(Lang::Fr, "/site --bind "), vec!["0.0.0.0", "127.0.0.1"]);
        assert_eq!(labels(Lang::Fr, "/mode p"), vec!["plan"]);
        assert_eq!(labels(Lang::Fr, "/model "), vec!["lead", "developer", "reviewer", "integrator", "solo"]);
        // Where the replacement starts: the word being typed, not the line.
        assert_eq!(menu(Lang::Fr, &[], "/remote op", Path::new("/")).from, 8);
        // An ordinary message is left alone, and every command is English.
        assert!(labels(Lang::Fr, "explique /remote").is_empty());
        assert!(COMMANDS.iter().all(|c| c.name.is_ascii()));
    }

    #[test]
    fn the_hint_says_what_a_command_takes_and_does() {
        assert_eq!(hint(Lang::En, "/remote pair").unwrap(), "/remote pair [NAME] — gives a token to pair one device (opens the port if needed)");
        assert!(hint(Lang::En, "/remote").unwrap().starts_with("/remote [open|pair|revoke|close] — remote access"));
        assert!(hint(Lang::En, "/nothing").is_none());
        assert!(hint(Lang::En, "hello").is_none());
    }

    #[test]
    fn files_follow_an_at_sign_folders_first() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "").unwrap();
        std::fs::write(dir.path().join("shot.png"), "").unwrap();
        std::fs::write(dir.path().join(".env"), "").unwrap();
        let found = menu(Lang::En, &[], "look at @s", dir.path());
        assert_eq!(found.from, 8);
        let inserts: Vec<&str> = found.choices.iter().map(|c| c.insert.as_str()).collect();
        assert_eq!(inserts, vec!["@src/", "@shot.png "]);
        let inside = menu(Lang::En, &[], "@src/", dir.path());
        assert_eq!(inside.choices[0].insert, "@src/main.rs ");
        // Hidden files only when asked for.
        assert!(menu(Lang::En, &[], "@", dir.path()).choices.iter().all(|c| !c.label.starts_with('.')));
        assert_eq!(menu(Lang::En, &[], "@.e", dir.path()).choices[0].label, ".env");
    }
}
