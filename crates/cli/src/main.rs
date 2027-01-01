//! serge-code: the terminal screen, the headless runner and the service.

mod commands;
mod console;
mod mcp;
mod render;
mod tui;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serge_code_core::client::{connect_or_start, Client};
use serge_code_core::config::Paths;
use serge_code_core::i18n::{t, Lang, Msg};
use serge_code_core::protocol::{RequestBody, SessionInfo};
use serge_code_core::service::{bind, Service};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "serge-code", version, about = "A terminal coding agent driven by a team of models")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Plan mode: read and propose, write nothing
    #[arg(long, global = true)]
    plan: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Run the service in the foreground (it normally starts by itself)
    Daemon,
    /// Send one request, print the answer, and exit
    Run {
        /// The request
        prompt: Vec<String>,
        /// Folder to work in (default: the current folder)
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Print the events as JSON lines instead of text
        #[arg(long)]
        json: bool,
    },
    /// List the sessions
    Sessions,
    /// Show the state of the service
    Status,
    /// Stop the service
    Stop,
    /// Keep the service running: start it with the machine, restart it if it stops
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
    /// Runs a program that can read everything but write only in the given folders
    #[command(hide = true)]
    SandboxExec {
        #[arg(long)]
        write: Vec<PathBuf>,
        #[arg(last = true, required = true)]
        program: Vec<String>,
    },
    /// Model providers: add one with its key, list, remove
    Provider {
        #[command(subcommand)]
        action: ProviderAction,
    },
    /// Connectors: MCP servers whose tools the lead is given
    Mcp {
        #[command(subcommand)]
        action: Option<McpAction>,
    },
    /// Remote access to this machine: status, open, close, pair, revoke
    Remote {
        #[command(subcommand)]
        action: Option<RemoteAction>,
    },
    /// Attach this screen to a Serge Code running on another machine
    Connect {
        /// host:port, or the ws://, wss:// or https:// address of the host
        address: String,
        /// Pairing token given by the host, the first time
        #[arg(long)]
        token: Option<String>,
        /// Name this device shows on the host (default: this machine's name)
        #[arg(long)]
        name: Option<String>,
    },
    /// The follow-up site: where it is; with options, move it or publish it
    Site {
        /// IP address to listen on: 127.0.0.1 (this machine only, the default)
        /// or 0.0.0.0 (every network of this machine)
        #[arg(long)]
        bind: Option<String>,
        /// Port to listen on (4781 by default)
        #[arg(long)]
        port: Option<u16>,
        /// Address the site is published at by a tunnel or a proxy, for
        /// example https://suivi.example.org; "" forgets it
        #[arg(long = "public-url")]
        public_url: Option<String>,
    },
    /// Manage the authorized folders
    Folder {
        #[command(subcommand)]
        action: FolderAction,
    },
}

#[derive(Subcommand)]
enum McpAction {
    /// List the connectors and their tools
    List,
    /// Add a connector and list its tools
    Add {
        name: String,
        /// The address of the MCP server, https://…
        url: String,
        /// Ask for a token (typed hidden) instead of signing in
        #[arg(long)]
        token: bool,
        /// When agreement is asked before a tool: writes (default), always, never
        #[arg(long)]
        confirm: Option<String>,
    },
    /// Sign in to the server of a connector with a browser
    SignIn {
        name: String,
        /// Where the server sends the browser back, when not the configured address
        #[arg(long)]
        redirect: Option<String>,
    },
    /// End a sign-in with the address the browser arrived at
    Finish { address: String },
    /// Forget what signing in left
    SignOut { name: String },
    /// When agreement is asked before a tool: writes, always, never
    Confirm { name: String, confirm: String },
    /// Remove a connector
    Remove { name: String },
}

async fn mcp(action: Option<McpAction>, paths: &Paths) -> Result<()> {
    let (client, _events) = connect_or_start(paths).await?;
    let lang = Lang::detect(client.request(RequestBody::Status).await?["language"].as_str());
    let fr = lang == Lang::Fr;
    match action.unwrap_or(McpAction::List) {
        McpAction::List => {
            let listing = client.request(RequestBody::McpList).await?;
            for connector in listing["connectors"].as_array().into_iter().flatten() {
                println!("{}", mcp::line(lang, connector));
                for line in mcp::tools(lang, connector) {
                    println!("{line}");
                }
            }
        }
        McpAction::Add { name, url, token, confirm } => {
            let token = if token { Some(ask_secret(if fr { "Jeton (masqué) : " } else { "Token (hidden): " })?) } else { None };
            let reply = client.request(RequestBody::McpAdd { name: name.clone(), url, token, confirm }).await?;
            println!("{}", mcp::line(lang, &reply));
            if reply["state"] == "sign_in" {
                println!("{} serge-code mcp sign-in {name}", if fr { "Ce serveur veut savoir qui l'appelle :" } else { "This server wants to know who calls:" });
            }
        }
        McpAction::SignIn { name, redirect } => {
            let reply = client.request(RequestBody::McpSignIn { name: name.clone(), redirect }).await?;
            println!("{}", if fr { "Ouvre cette page dans un navigateur et connecte-toi :" } else { "Open this page in a browser and sign in:" });
            println!("{}", reply["url"].as_str().unwrap_or(""));
            // Ends by itself when the browser is on this machine; from
            // elsewhere, the address it ends on is pasted here.
            let pasted = ask(if fr { "Adresse où le navigateur est arrivé (Entrée si la page a dit que c'est fait) : " } else { "Address the browser arrived at (Enter if the page said it is done): " })?;
            if !pasted.is_empty() {
                client.request(RequestBody::McpFinish { callback: pasted }).await?;
            }
            let listing = client.request(RequestBody::McpList).await?;
            if let Some(connector) = listing["connectors"].as_array().into_iter().flatten().find(|c| c["name"] == name.as_str()) {
                println!("{}", mcp::line(lang, connector));
            }
        }
        McpAction::Finish { address } => {
            let reply = client.request(RequestBody::McpFinish { callback: address }).await?;
            println!("{}", mcp::line(lang, &reply["connector"]));
        }
        McpAction::SignOut { name } => {
            client.request(RequestBody::McpSignOut { name }).await?;
        }
        McpAction::Confirm { name, confirm } => {
            let reply = client.request(RequestBody::McpSet { name, confirm: Some(confirm), enabled: None, token: None, trust: None, untrust: None }).await?;
            println!("{}", mcp::line(lang, &reply));
        }
        McpAction::Remove { name } => {
            client.request(RequestBody::McpRemove { name }).await?;
        }
    }
    Ok(())
}

#[derive(Subcommand)]
enum ProviderAction {
    /// Add a provider: where the key comes from, the key, then the models to keep
    Add,
    /// List the providers
    List,
    /// Remove a provider
    Remove { name: String },
    /// Replace the key of a provider; its models and the roles stay
    Key { name: String },
}

/// Confines this process with Landlock, then becomes the program: reading
/// stays open everywhere, writing is kept to the folders given.
fn sandbox_exec(write: Vec<PathBuf>, program: Vec<String>) -> Result<()> {
    use landlock::{path_beneath_rules, Access, AccessFs, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, ABI};
    use std::os::unix::process::CommandExt;
    let abi = ABI::V3;
    let existing: Vec<PathBuf> = write.into_iter().filter(|folder| folder.exists()).collect();
    let status = Ruleset::default()
        .handle_access(AccessFs::from_all(abi))?
        .create()?
        .add_rules(path_beneath_rules(["/"], AccessFs::from_read(abi)))?
        .add_rules(path_beneath_rules(&existing, AccessFs::from_all(abi)))?
        .restrict_self()?;
    // Running unconfined while saying otherwise would be worse than not running.
    anyhow::ensure!(status.ruleset != RulesetStatus::NotEnforced, "this kernel does not support Landlock: set isolation = \"none\" in [commands]");
    let error = std::process::Command::new(&program[0]).args(&program[1..]).exec();
    Err(error).with_context(|| format!("cannot run {}", program[0]))
}

fn ask(prompt: &str) -> Result<String> {
    use std::io::Write;
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

/// Reads a line without showing it: for an API key.
fn ask_secret(prompt: &str) -> Result<String> {
    use std::os::fd::AsRawFd;
    let fd = std::io::stdin().as_raw_fd();
    let mut settings: libc::termios = unsafe { std::mem::zeroed() };
    let terminal = unsafe { libc::tcgetattr(fd, &mut settings) } == 0;
    if terminal {
        let mut hidden = settings;
        hidden.c_lflag &= !libc::ECHO;
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &hidden) };
    }
    let typed = ask(prompt);
    if terminal {
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &settings) };
        println!();
    }
    typed
}

async fn provider(action: ProviderAction, paths: &Paths) -> Result<()> {
    let (client, _events) = connect_or_start(paths).await?;
    let lang = Lang::detect(client.request(RequestBody::Status).await?["language"].as_str());
    let fr = lang == Lang::Fr;
    let listing = client.request(RequestBody::ProviderList).await?;
    match action {
        ProviderAction::List => {
            for provider in listing["providers"].as_array().into_iter().flatten() {
                let key = t(lang, if provider["has_key"].as_bool().unwrap_or(false) { Msg::ProviderKey } else { Msg::ProviderNoKey });
                println!("{} ({}) · {} · {key}", provider["name"].as_str().unwrap_or(""), provider["kind"].as_str().unwrap_or(""), provider["base_url"].as_str().unwrap_or(""));
            }
        }
        ProviderAction::Key { name } => {
            let key = ask_secret(if fr { "Nouvelle clé d'API (masquée) : " } else { "New API key (hidden): " })?;
            let reply = client.request(RequestBody::ProviderKey { name, key }).await?;
            match reply["warning"].as_str() {
                Some(warning) => println!("{} ({warning})", if fr { "Clé enregistrée, sans avoir pu l'essayer" } else { "Key saved, without a way to try it" }),
                None => println!("{}", if fr { "Clé remplacée : le fournisseur l'accepte." } else { "Key replaced: the provider accepts it." }),
            }
        }
        ProviderAction::Remove { name } => {
            client.request(RequestBody::ProviderRemove { name }).await?;
            println!("{}", t(lang, Msg::ProviderRemoved));
        }
        ProviderAction::Add => {
            let kinds: Vec<String> = listing["kinds"].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(str::to_string)).collect();
            println!("{}", if fr { "D'où vient la clé ?" } else { "Where does the key come from?" });
            for (index, kind) in kinds.iter().enumerate() {
                println!("{:>3}. {kind}", index + 1);
            }
            let chosen = ask(if fr { "Numéro : " } else { "Number: " })?;
            let kind = chosen.parse::<usize>().ok().and_then(|n| kinds.get(n.wrapping_sub(1))).cloned().context(if fr { "choix inconnu" } else { "unknown choice" })?;
            let name = Some(ask(&format!("{} [{kind}] : ", if fr { "Nom" } else { "Name" }))?).filter(|n| !n.is_empty()).unwrap_or_else(|| kind.clone());
            let base_url = match kind.as_str() {
                "openai-compatible" => Some(ask(if fr { "Adresse de l'API (jusqu'à /v1) : " } else { "API address (up to /v1): " })?),
                "ollama" => Some(ask(if fr { "Adresse [http://localhost:11434/v1] : " } else { "Address [http://localhost:11434/v1]: " })?).filter(|a| !a.is_empty()),
                _ => None,
            };
            let key = if kind == "ollama" { None } else { Some(ask_secret(if fr { "Clé d'API (masquée) : " } else { "API key (hidden): " })?) };
            let reply = client.request(RequestBody::ProviderAdd { name: name.clone(), kind, key, base_url }).await?;
            if let Some(warning) = reply["warning"].as_str() {
                println!("{} {warning}", t(lang, Msg::Error));
            }
            let models: Vec<serde_json::Value> = reply["models"].as_array().cloned().unwrap_or_default();
            if models.is_empty() {
                println!("{}", if fr { "Fournisseur enregistré. Sa liste de modèles n'a pas pu être lue : donne les noms avec /model." } else { "Provider saved. Its list of models could not be read: give the names with /model." });
                return Ok(());
            }
            for (index, model) in models.iter().enumerate() {
                println!("{}", console::model_line(lang, index, model, &[]));
            }
            let chosen = ask(if fr { "Modèles à garder (numéros séparés par des virgules ; Entrée : ceux dont le prix est connu) : " } else { "Models to keep (numbers separated by commas; Enter: those with a known price): " })?;
            let kept: Vec<String> = if chosen.is_empty() {
                models.iter().filter(|m| m["known"].as_bool().unwrap_or(false)).filter_map(|m| m["id"].as_str().map(str::to_string)).collect()
            } else {
                chosen.split(',').filter_map(|n| n.trim().parse::<usize>().ok()).filter_map(|n| models.get(n.wrapping_sub(1))).filter_map(|m| m["id"].as_str().map(str::to_string)).collect()
            };
            println!("{} {}", t(lang, Msg::ModelsKept), kept.join(", "));
            client.request(RequestBody::ModelsSet { provider: name.clone(), models: kept }).await?;
            println!("{}", t(lang, Msg::ModelUsage));
        }
    }
    Ok(())
}

#[derive(Subcommand)]
enum ServiceAction {
    /// Install and start the service as a systemd user unit
    Install,
    /// Stop the permanent service and remove the unit
    Uninstall,
    /// Restart the service, for example after an update of the program
    Restart,
}

fn systemctl(args: &[&str]) -> Result<bool> {
    Ok(std::process::Command::new("systemctl").arg("--user").args(args).status().context("systemctl is not available")?.success())
}

async fn service(action: ServiceAction, paths: &Paths) -> Result<()> {
    use serge_code_core::client::{unit_file, UNIT};
    let lang = Lang::detect(None);
    let unit = unit_file().context("no configuration directory")?;
    match action {
        ServiceAction::Install => {
            let exe = std::env::current_exe()?;
            let path = std::env::var("PATH").unwrap_or_default();
            // The tools models run (git, node, test runners) are found through
            // PATH, which systemd does not take from the shell: it is written down.
            let text = format!(
                "[Unit]\nDescription=Serge Code service\nAfter=network-online.target\n\n[Service]\nExecStart={} daemon\nRestart=always\nRestartSec=2\nEnvironment=PATH={path}\n\n[Install]\nWantedBy=default.target\n",
                exe.display()
            );
            std::fs::create_dir_all(unit.parent().context("no unit directory")?)?;
            // A service started by hand holds the socket: stop it first.
            if let Ok((client, _events)) = Client::connect(&paths.socket).await {
                let _ = client.request(RequestBody::Shutdown).await;
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            }
            std::fs::write(&unit, text)?;
            systemctl(&["daemon-reload"])?;
            anyhow::ensure!(systemctl(&["enable", "--now", UNIT])?, "systemd could not start the service");
            println!("{}", t(lang, Msg::ServiceInstalled));
            // The permanent service does not see the variables of this shell:
            // a key that only lives there would be missing once installed.
            let config = serge_code_core::config::Config::load(paths).unwrap_or_default();
            for (name, provider) in &config.providers {
                if let Some(variable) = provider.key.as_deref().and_then(|key| key.strip_prefix("env:")) {
                    let stored = serge_code_core::config::has_stored_key(paths, name);
                    if std::env::var(variable).map(|v| !v.is_empty()).unwrap_or(false) && !stored {
                        println!("{} {name} ({variable}) : serge-code provider add", t(lang, Msg::ServiceKeyInShell));
                    }
                }
            }
        }
        ServiceAction::Uninstall => {
            let _ = systemctl(&["disable", "--now", UNIT]);
            let _ = std::fs::remove_file(&unit);
            let _ = systemctl(&["daemon-reload"]);
            println!("{}", t(lang, Msg::ServiceRemoved));
        }
        ServiceAction::Restart => {
            if unit.exists() {
                anyhow::ensure!(systemctl(&["restart", UNIT])?, "systemd could not restart the service");
            } else if let Ok((client, _events)) = Client::connect(&paths.socket).await {
                let _ = client.request(RequestBody::Shutdown).await;
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            }
            let (client, _events) = connect_or_start(paths).await?;
            println!("serge-code {}", client.request(RequestBody::Status).await?["version"].as_str().unwrap_or("?"));
        }
    }
    Ok(())
}

#[derive(Subcommand)]
enum RemoteAction {
    /// Show the port, this host's fingerprint and the paired devices
    Status,
    /// Open the remote port; the options are remembered
    Open {
        /// IP address to listen on: 127.0.0.1 (this machine only, the default),
        /// 0.0.0.0 (every network of this machine), or one of its addresses
        #[arg(long)]
        bind: Option<String>,
        /// Port to listen on (4780 by default)
        #[arg(long)]
        port: Option<u16>,
        /// Address devices must use when a tunnel or a proxy stands in front,
        /// for example wss://code.example.org; "" forgets it
        #[arg(long)]
        address: Option<String>,
    },
    /// Close the remote port and every remote connection
    Close,
    /// Issue a pairing token for one new device
    Pair { name: Option<String> },
    /// Forget a device, by name or fingerprint
    Revoke { device: String },
}

#[derive(Subcommand)]
enum FolderAction {
    /// Authorize a folder and its sub-folders (default: the current folder)
    Add { path: Option<PathBuf> },
    /// List the authorized folders
    List,
}

async fn daemon(paths: Paths) -> Result<()> {
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_ansi(false).init();
    // The socket first: it proves no other service owns these sessions.
    let listener = bind(&paths)?;
    let service = Service::from_disk(paths.clone())?;
    let shutdown = service.shutdown.clone();
    tokio::spawn(async move {
        use tokio::signal::unix::{signal, SignalKind};
        let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else {
            return;
        };
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
        shutdown.cancel();
    });
    tracing::info!("serge-code {} listening on {}", serge_code_core::VERSION, paths.socket.display());
    service.serve(listener).await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    Ok(())
}

fn session_line(lang: Lang, index: usize, info: &SessionInfo) -> String {
    let state = if info.asking {
        format!("[{}] ", t(lang, Msg::Asking))
    } else if info.working {
        format!("[{}] ", t(lang, Msg::Working))
    } else if info.queued > 0 {
        format!("[{} : {}] ", t(lang, Msg::Waiting), info.queued)
    } else {
        String::new()
    };
    let title = if info.title.is_empty() { "—" } else { &info.title };
    format!("{:>3}. {state}{title}  ({} · {})", index + 1, info.cwd.display(), info.id)
}

async fn sessions(client: &Client) -> Result<Vec<SessionInfo>> {
    let reply = client.request(RequestBody::ListSessions).await?;
    Ok(serde_json::from_value(reply["sessions"].clone())?)
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let paths = Paths::from_env()?;
    match cli.command {
        None => console::run(paths, cli.plan).await,
        Some(Command::Daemon) => daemon(paths).await,
        Some(Command::Run { prompt, cwd, json }) => {
            let prompt = prompt.join(" ");
            anyhow::ensure!(!prompt.trim().is_empty(), "the request is empty");
            let cwd = match cwd {
                Some(cwd) => cwd,
                None => std::env::current_dir()?,
            };
            let code = console::run_once(paths, prompt, cwd, cli.plan, json).await?;
            std::process::exit(code);
        }
        Some(Command::Sessions) => {
            let (client, _events) = connect_or_start(&paths).await?;
            let status = client.request(RequestBody::Status).await?;
            let lang = Lang::detect(status["language"].as_str());
            let list = sessions(&client).await?;
            if list.is_empty() {
                println!("{}", t(lang, Msg::NoSessions));
            }
            for (index, info) in list.iter().enumerate() {
                println!("{}", session_line(lang, index, info));
            }
            Ok(())
        }
        Some(Command::Status) => {
            let (client, _events) = connect_or_start(&paths).await?;
            let status = client.request(RequestBody::Status).await?;
            println!("{}", serde_json::to_string_pretty(&status)?);
            Ok(())
        }
        Some(Command::Stop) => {
            let Ok((client, _events)) = Client::connect(&paths.socket).await else {
                println!("{}", t(Lang::detect(None), Msg::ServiceStopped));
                return Ok(());
            };
            let status = client.request(RequestBody::Status).await?;
            client.request(RequestBody::Shutdown).await?;
            println!("{}", t(Lang::detect(status["language"].as_str()), Msg::ServiceStopped));
            Ok(())
        }
        Some(Command::SandboxExec { write, program }) => sandbox_exec(write, program),
        Some(Command::Service { action }) => service(action, &paths).await,
        Some(Command::Provider { action }) => provider(action, &paths).await,
        Some(Command::Mcp { action }) => mcp(action, &paths).await,
        Some(Command::Connect { address, token, name }) => console::run_remote(paths, address, token, name, cli.plan).await,
        Some(Command::Remote { action }) => {
            let (client, _events) = connect_or_start(&paths).await?;
            let lang = Lang::detect(client.request(RequestBody::Status).await?["language"].as_str());
            match action {
                Some(RemoteAction::Open { bind, port, address }) => {
                    client.request(RequestBody::RemoteOpen { bind, port, address }).await?;
                }
                Some(RemoteAction::Close) => {
                    client.request(RequestBody::RemoteClose).await?;
                }
                Some(RemoteAction::Pair { name }) => {
                    let reply = client.request(RequestBody::RemotePair { name }).await?;
                    for line in console::token_lines(lang, &reply, "serge-code remote") {
                        println!("{}", tui::plain(&line));
                    }
                    return Ok(());
                }
                Some(RemoteAction::Revoke { device }) => {
                    client.request(RequestBody::RemoteRevoke { device }).await?;
                    println!("{}", t(lang, Msg::RemoteRevoked));
                }
                Some(RemoteAction::Status) | None => {}
            }
            for line in console::remote_lines(lang, &client.request(RequestBody::RemoteStatus).await?, "serge-code remote") {
                println!("{}", tui::plain(&line));
            }
            Ok(())
        }
        Some(Command::Site { bind, port, public_url }) => {
            let (client, _events) = connect_or_start(&paths).await?;
            let lang = Lang::detect(client.request(RequestBody::Status).await?["language"].as_str());
            let site = client.request(RequestBody::SiteSet { bind, port, public_url }).await?;
            for line in console::site_lines(lang, &site, "serge-code site") {
                println!("{}", tui::plain(&line));
            }
            Ok(())
        }
        Some(Command::Folder { action }) => {
            let (client, _events) = connect_or_start(&paths).await?;
            let status = client.request(RequestBody::Status).await?;
            let lang = Lang::detect(status["language"].as_str());
            match action {
                FolderAction::Add { path } => {
                    let path = match path {
                        Some(path) => path,
                        None => std::env::current_dir()?,
                    };
                    let path = path.canonicalize().with_context(|| format!("{}", path.display()))?;
                    let reply = client.request(RequestBody::AuthorizeFolder { path }).await?;
                    println!("{} {}", t(lang, Msg::Authorized), reply["path"].as_str().unwrap_or(""));
                }
                FolderAction::List => {
                    for folder in status["folders"].as_array().into_iter().flatten() {
                        println!("{}", folder.as_str().unwrap_or(""));
                    }
                }
            }
            Ok(())
        }
    }
}
