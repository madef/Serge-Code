//! Interface texts. French and English today; the catalogue is one match per
//! message, so that a language is added in one place.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Fr,
    En,
}

impl Lang {
    /// The configured language, else the one of the environment, else English.
    pub fn detect(configured: Option<&str>) -> Self {
        let from_env = || ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()));
        match configured.map(str::to_string).or_else(from_env) {
            Some(value) if value.to_lowercase().starts_with("fr") => Lang::Fr,
            _ => Lang::En,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Msg {
    Help,
    QueuedHint,
    FromAnotherScreen,
    Unqueued,
    EndDone,
    EndStopped,
    EndError,
    EndStepLimit,
    TokensIn,
    TokensCached,
    TokensOut,
    CostUnknown,
    AskAuthorize,
    Authorized,
    NotAuthorized,
    FolderHint,
    NothingQueued,
    QueuedWhileWorking,
    NothingRunning,
    Stopping,
    ModeIs,
    NoSessions,
    NoSession,
    HelpTitle,
    SessionsPick,
    RemoveAsk,
    RemoveDetail,
    Copied,
    NothingToCopy,
    RemoteCloseAsk,
    RemoteCloseDetail,
    PairNameAsk,
    PairNameDetail,
    RevokeAsk,
    RevokeDetail,
    RevokePick,
    ProjectsPick,
    PickNew,
    StateWorking,
    StateAsking,
    StateQueued,
    StateIdle,
    AnswerYesNo,
    NothingDone,
    ServiceKeyInShell,
    QuestionGone,
    WorktreeForNext,
    SessionOpened,
    SessionRemoved,
    NewSession,
    UnknownCommand,
    InterruptHint,
    Bye,
    ServiceStopped,
    ServiceGone,
    NoKey,
    Working,
    Waiting,
    SendDirect,
    SendQueue,
    CostTotal,
    Error,
    LoadUsage,
    RoleLead,
    RoleDeveloper,
    RoleReviewer,
    RoleIntegrator,
    ReviewOk,
    ReviewRemarks,
    NoSkills,
    RemoteOpen,
    RemoteClosed,
    RemoteThisHost,
    RemoteNoDevice,
    RemoteConnected,
    RemoteToken,
    RemoteTokenHow,
    RemoteAddresses,
    RemoteLocalOnly,
    RemoteLocalOnlyHow,
    RemoteCompare,
    RemoteRevoked,
    RemoteUsage,
    ConnectedTo,
    Paired,
    PairingNeeded,
    AskToken,
    ConnectUsage,
    NoProjects,
    FolderIs,
    CdUsage,
    Disconnected,
    Reconnecting,
    Reconnected,
    SessionsHere,
    SessionsHereHint,
    VersionDiffers,
    ServiceInstalled,
    ServiceRemoved,
    SessionGone,
    AskWrite,
    AskWriteHow,
    AskAnswerHow,
    Asking,
    Answered,
    Refused,
    Compacted,
    FolderNow,
    CapturesReady,
    NoDiff,
    ProviderAddHow,
    ProviderKey,
    ProviderNoKey,
    ProviderRemoved,
    ModelsKept,
    ModelsHow,
    ModelUsage,
    ModelForNext,
    LevelSession,
    LevelProject,
    Attached,
    NoFile,
    SiteAt,
    SitePublic,
    SiteLocalOnly,
    SiteOpenNetworks,
    SiteOff,
    SiteUsage,
    RemoteNext,
    RemoteNextOpen,
    Folders,
    NoFolder,
}

pub fn t(lang: Lang, msg: Msg) -> &'static str {
    let (fr, en) = match msg {
        Msg::Help => (
            "Commandes :\n  /new          nouvelle session\n  /sessions     liste des sessions\n  /load N       ouvre la session numéro N de la liste\n  /remove       supprime la session courante\n  /go           lance le travail sur les messages en attente\n  /unqueue N     retire le message en attente numéro N\n  /mode [plan|auto]  change de mode de travail\n  /stop         interrompt le travail en cours\n  /cost         coût de la session\n  /skills       liste des skills ; /nom-du-skill en lance un\n  /projects      projets des dossiers autorisés ; /cd N ou /cd CHEMIN en choisit un\n  /folders     dossiers autorisés ; /authorize [CHEMIN] en ajoute un\n  /diff         changements de la session ; /worktree la passe dans un worktree à elle\n  /commit, /mr  commit, demande de fusion (ce sont des skills)\n  /providers, /models, /model   fournisseurs, modèles gardés, modèle de chaque rôle\n  /site [--bind IP] [--port N] [--public-url ADRESSE]  site de suivi : où il est, le déplacer, le publier\n  /captures     prend des captures maintenant\n  @chemin       dans un message : joint ce fichier (image, PDF, texte…)\n  /remote       accès distant : état ; open, close, pair [NOM], revoke NOM\n  Tab           complète une commande et ses options\n  /connect ADRESSE [JETON]  relie cet écran à un Serge Code distant\n  /help         cette liste\n  /quit         quitte l'écran (le service continue)",
            "Commands:\n  /new          new session\n  /sessions     list sessions\n  /load N       open session number N of the list\n  /remove       delete the current session\n  /go           start the work on the queued messages\n  /unqueue N    remove queued message number N\n  /mode [plan|auto]  change the working mode\n  /stop         interrupt the work in progress\n  /cost         cost of the session\n  /skills       list the skills; /skill-name starts one\n  /projects     projects of the authorized folders; /cd N or /cd PATH picks one\n  /folders      authorized folders; /authorize [PATH] adds one\n  /diff         changes of the session; /worktree moves it into a worktree of its own\n  /commit, /mr  commit, merge request (they are skills)\n  /providers, /models, /model   providers, models kept, model of each role\n  /site [--bind IP] [--port N] [--public-url ADDRESS]  follow-up site: where it is, move it, publish it\n  /captures     takes screenshots now\n  @path         in a message: attaches that file (image, PDF, text…)\n  /remote       remote access: state; open, close, pair [NAME], revoke NAME\n  Tab           completes a command and its options\n  /connect ADDRESS [TOKEN]  attach this screen to a remote Serge Code\n  /help         this list\n  /quit         leave this screen (the service keeps running)",
        ),
        Msg::QueuedHint => ("en attente — /go pour lancer", "queued — /go to start"),
        Msg::FromAnotherScreen => ("depuis un autre écran", "from another screen"),
        Msg::Unqueued => ("message retiré de la file", "message removed from the queue"),
        Msg::EndDone => ("terminé", "done"),
        Msg::EndStopped => ("interrompu", "stopped"),
        Msg::EndError => ("arrêté sur une erreur", "ended on an error"),
        Msg::EndStepLimit => ("en pause : limite d'étapes atteinte, écris « continue » pour poursuivre", "paused: step limit reached, write \"continue\" to go on"),
        Msg::TokensIn => ("jetons en entrée", "input tokens"),
        Msg::TokensCached => ("en cache", "cached"),
        Msg::TokensOut => ("en sortie", "output"),
        Msg::CostUnknown => ("coût inconnu", "cost unknown"),
        Msg::AskAuthorize => ("Ce dossier n'est pas autorisé. L'autoriser, avec ses sous-dossiers ? (o/n)", "This folder is not authorized. Authorize it, with its sub-folders? (y/n)"),
        Msg::Authorized => ("Dossier autorisé :", "Folder authorized:"),
        Msg::NotAuthorized => ("Dossier non autorisé : rien n'est lancé.", "Folder not authorized: nothing was started."),
        Msg::FolderHint => ("Ce dossier n'est pas autorisé. Lance : serge-code folder add", "This folder is not authorized. Run: serge-code folder add"),
        Msg::NothingQueued => ("Aucun message en attente.", "No queued message."),
        Msg::QueuedWhileWorking => ("Un travail est en cours : les messages en attente partiront quand il aura fini.", "Work is in progress: the queued messages will start when it ends."),
        Msg::NothingRunning => ("Aucun travail en cours.", "Nothing is running."),
        Msg::Stopping => ("Interruption demandée…", "Stopping…"),
        Msg::ModeIs => ("mode :", "mode:"),
        Msg::NoSessions => ("Aucune session.", "No session."),
        Msg::WorktreeForNext => ("La session qui commencera au prochain message travaillera dans son propre worktree.", "The session that starts with the next message will work in a worktree of its own."),
        Msg::QuestionGone => ("Cette question n'attend plus de réponse.", "This question is no longer waiting for an answer."),
        Msg::ServiceKeyInShell => ("La clé de ce fournisseur vient d'une variable de ce terminal, que le service permanent ne voit pas. Enregistrez-la :", "The key of this provider comes from a variable of this terminal, which the permanent service does not see. Store it:"),
        Msg::HelpTitle => ("Commandes", "Commands"),
        Msg::SessionsPick => ("Reprendre une session", "Resume a session"),
        Msg::RemoveAsk => ("Supprimer cette session ?", "Delete this session?"),
        Msg::RemoveDetail => ("Sa conversation et ses captures sont effacées pour de bon. Les fichiers du projet ne sont pas touchés.", "Its conversation and its screenshots are erased for good. The files of the project are not touched."),
        Msg::Copied => ("Dernière réponse copiée dans le presse-papiers.", "Last answer copied to the clipboard."),
        Msg::NothingToCopy => ("Rien à copier pour l'instant.", "Nothing to copy yet."),
        Msg::RemoteCloseAsk => ("Fermer l'accès distant ?", "Close remote access?"),
        Msg::RemoteCloseDetail => ("Le port se ferme et les appareils connectés sont coupés ; ils restent associés. Connectés en ce moment :", "The port closes and connected devices are dropped; they stay paired. Connected right now:"),
        Msg::PairNameAsk => ("Nom de l'appareil à associer", "Name of the device to pair"),
        Msg::PairNameDetail => ("Par exemple « telephone ». C'est le nom qui apparaîtra dans la liste des appareils. Vide : l'appareil donnera le sien.", "For example \"phone\". It is the name the list of devices will show. Empty: the device will give its own."),
        Msg::RevokeAsk => ("Oublier l'appareil", "Forget the device"),
        Msg::RevokeDetail => ("Ses connexions sont coupées tout de suite. Il faudra un nouveau jeton pour le réassocier.", "Its connections are cut at once. It will need a new token to be paired again."),
        Msg::RevokePick => ("Quel appareil oublier ?", "Which device to forget?"),
        Msg::ProjectsPick => ("Choisir un projet", "Pick a project"),
        Msg::PickNew => ("Nouvelle session", "New session"),
        Msg::StateWorking => ("au travail", "working"),
        Msg::StateAsking => ("attend une réponse", "waiting for an answer"),
        Msg::StateQueued => ("messages en attente", "messages queued"),
        Msg::StateIdle => ("au repos", "idle"),
        Msg::AnswerYesNo => ("Réponds y (oui) ou n (non).", "Answer y (yes) or n (no)."),
        Msg::NothingDone => ("Rien n'a été fait.", "Nothing was done."),
        Msg::NoSession => ("Pas de session ouverte : écris un message pour en commencer une.", "No open session: write a message to start one."),
        Msg::SessionOpened => ("session", "session"),
        Msg::SessionRemoved => ("Session supprimée.", "Session deleted."),
        Msg::NewSession => ("Nouvelle session au prochain message.", "A new session starts with your next message."),
        Msg::UnknownCommand => ("Commande inconnue. /help pour la liste.", "Unknown command. /help for the list."),
        Msg::InterruptHint => ("Ctrl-D ou /quit pour quitter.", "Ctrl-D or /quit to leave."),
        Msg::Bye => ("À bientôt. Le service continue en arrière-plan.", "Bye. The service keeps running in the background."),
        Msg::ServiceStopped => ("Service arrêté.", "Service stopped."),
        Msg::ServiceGone => ("Le service s'est arrêté.", "The service stopped."),
        Msg::NoKey => ("aucune clé d'API trouvée pour ce modèle", "no API key found for this model"),
        Msg::Working => ("au travail", "working"),
        Msg::Waiting => ("en attente", "queued"),
        Msg::SendDirect => ("Entrée lance le travail", "Enter starts the work"),
        Msg::SendQueue => ("Entrée met en attente, /go lance le travail", "Enter queues, /go starts the work"),
        Msg::CostTotal => ("Coût de la session :", "Cost of the session:"),
        Msg::Error => ("Erreur :", "Error:"),
        Msg::RoleLead => ("chef d'équipe", "lead"),
        Msg::RoleDeveloper => ("développeur", "developer"),
        Msg::RoleReviewer => ("relecteur", "reviewer"),
        Msg::RoleIntegrator => ("intégrateur", "integrator"),
        Msg::ReviewOk => ("relecture : accord", "review: approved"),
        Msg::ReviewRemarks => ("relecture : à reprendre", "review: changes asked"),
        Msg::NoSkills => ("Aucun skill.", "No skill."),
        Msg::RemoteOpen => ("Accès distant ouvert sur", "Remote access open on"),
        Msg::RemoteClosed => ("Accès distant fermé.", "Remote access closed."),
        Msg::RemoteThisHost => ("empreinte de cet hôte :", "fingerprint of this host:"),
        Msg::RemoteNoDevice => ("Aucun appareil associé.", "No paired device."),
        Msg::RemoteConnected => ("connecté", "connected"),
        Msg::RemoteToken => ("Jeton d'association · un seul appareil · valable", "Pairing token · one device · valid for"),
        Msg::RemoteTokenHow => ("Depuis un autre Serge Code : serge-code connect ADRESSE --token JETON", "From another Serge Code: serge-code connect ADDRESS --token TOKEN"),
        Msg::RemoteAddresses => ("Adresse à saisir sur l'appareil", "Address to type on the device"),
        Msg::RemoteLocalOnly => ("Le port n'écoute que sur cette machine : aucun autre appareil ne peut encore l'atteindre.", "The port listens on this machine only: no other device can reach it yet."),
        Msg::RemoteLocalOnlyHow => ("Sur le réseau : open --bind 0.0.0.0   ·   derrière un tunnel : open --address wss://NOM", "On the network: open --bind 0.0.0.0   ·   behind a tunnel: open --address wss://NAME"),
        Msg::RemoteCompare => ("Empreinte de cet hôte, à comparer avec celle que l'appareil affiche", "Fingerprint of this host, to compare with the one the device shows"),
        Msg::RemoteRevoked => ("Appareil révoqué.", "Device revoked."),
        Msg::RemoteUsage => ("/remote [open [--bind IP] [--port N] [--address ADRESSE] | close | pair [nom] | revoke nom]", "/remote [open [--bind IP] [--port N] [--address ADDRESS] | close | pair [name] | revoke name]"),
        Msg::ConnectedTo => ("Connecté à l'hôte", "Connected to host"),
        Msg::Paired => ("Appareil associé : le jeton ne sera plus demandé.", "Device paired: the token will not be asked again."),
        Msg::PairingNeeded => ("Cet hôte n'est pas encore associé. Demande-lui un jeton (/remote pair), puis : /connect ADRESSE JETON", "This host is not paired yet. Ask it for a token (/remote pair), then: /connect ADDRESS TOKEN"),
        Msg::AskToken => ("Jeton d'association donné par l'hôte : ", "Pairing token given by the host: "),
        Msg::ConnectUsage => ("/connect ADRESSE [JETON]", "/connect ADDRESS [TOKEN]"),
        Msg::NoProjects => ("Aucun projet trouvé dans les dossiers autorisés.", "No project found in the authorized folders."),
        Msg::FolderIs => ("dossier :", "folder:"),
        Msg::CdUsage => ("/cd CHEMIN, ou /cd N après /projects", "/cd PATH, or /cd N after /projects"),
        Msg::Disconnected => ("La connexion à l'hôte est fermée.", "The connection to the host is closed."),
        Msg::Reconnecting => ("Connexion perdue. Reconnexion en cours…", "Connection lost. Reconnecting…"),
        Msg::Reconnected => ("Reconnecté.", "Reconnected."),
        Msg::SessionsHere => ("Sessions de ce dossier :", "Sessions of this folder:"),
        Msg::SessionsHereHint => ("/load N pour en reprendre une, ou écris ton message pour en commencer une nouvelle.", "/load N to resume one, or write your message to start a new one."),
        Msg::VersionDiffers => ("Le service tourne dans une autre version que ce programme :", "The service runs another version than this program:"),
        Msg::ServiceInstalled => ("Service installé : il démarre avec la machine et redémarre seul.", "Service installed: it starts with the machine and restarts by itself."),
        Msg::ServiceRemoved => ("Service permanent retiré.", "Permanent service removed."),
        Msg::SessionGone => ("La session n'existe plus sur le service.", "The session no longer exists on the service."),
        Msg::AskWrite => ("Serge Code veut écrire hors des dossiers autorisés. Autoriser ce dossier ?", "Serge Code wants to write outside the authorized folders. Authorize this folder?"),
        Msg::AskWriteHow => ("Réponds o (oui) ou n (non).", "Answer y (yes) or n (no)."),
        Msg::AskAnswerHow => ("Écris ta réponse (ou le numéro d'une proposition).", "Write your answer (or the number of a suggestion)."),
        Msg::Asking => ("attend ta réponse", "waits for your answer"),
        Msg::Answered => ("Dossier autorisé.", "Folder authorized."),
        Msg::Refused => ("Refusé.", "Refused."),
        Msg::Compacted => ("conversation résumée pour faire de la place, jetons avant :", "conversation summarized to make room, tokens before:"),
        Msg::FolderNow => ("la session travaille maintenant dans", "the session now works in"),
        Msg::CapturesReady => ("captures avant-après :", "before/after screenshots:"),
        Msg::NoDiff => ("Aucun changement.", "No change."),
        Msg::ProviderAddHow => ("Pour ajouter un fournisseur avec sa clé (saisie masquée), lance dans un terminal : serge-code provider add", "To add a provider with its key (hidden input), run in a terminal: serge-code provider add"),
        Msg::ProviderKey => ("clé présente", "key present"),
        Msg::ProviderNoKey => ("pas de clé", "no key"),
        Msg::ProviderRemoved => ("Fournisseur retiré.", "Provider removed."),
        Msg::ModelsKept => ("Modèles gardés :", "Models kept:"),
        Msg::ModelsHow => ("/models NOM pour voir la liste, puis /models NOM 1,3,5 (ou « all ») pour choisir.", "/models NAME to see the list, then /models NAME 1,3,5 (or \"all\") to choose."),
        Msg::ModelForNext => ("Noté pour la session qui va commencer.", "Noted for the session about to start."),
        Msg::LevelSession => ("choisi pour cette session", "chosen for this session"),
        Msg::LevelProject => ("choisi pour ce projet", "chosen for this project"),
        Msg::ModelUsage => ("/model RÔLE fournisseur/modèle [effort] : pour cette session ; ajoute --project ou --global pour l'enregistrer. Rôles : lead, developer, reviewer, integrator, summary, solo", "/model ROLE provider/model [effort]: for this session; add --project or --global to record it. Roles: lead, developer, reviewer, integrator, summary, solo"),
        Msg::Attached => ("joint :", "attached:"),
        Msg::NoFile => ("fichier introuvable :", "file not found:"),
        Msg::SiteAt => ("Site de suivi :", "Follow-up site:"),
        Msg::SitePublic => ("adresse publique :", "public address:"),
        Msg::SiteLocalOnly => ("Il n'écoute que sur cette machine.", "It listens on this machine only."),
        Msg::SiteOpenNetworks => ("Il écoute sur les réseaux de cette machine, sans mot de passe : à vous de le protéger s'il est publié.", "It listens on the networks of this machine, without a password: protecting it is up to you if it is published."),
        Msg::SiteOff => ("Le site de suivi est désactivé dans la configuration ([site] enabled).", "The follow-up site is disabled in the configuration ([site] enabled)."),
        Msg::SiteUsage => ("Pour le déplacer ou le publier : site [--bind IP] [--port N] [--public-url ADRESSE]", "To move or publish it: site [--bind IP] [--port N] [--public-url ADDRESS]"),
        Msg::RemoteNext => ("Ensuite : pair [NOM] donne un jeton pour un appareil · revoke NOM en oublie un · close ferme tout", "Next: pair [NAME] gives a token for one device · revoke NAME forgets one · close closes everything"),
        Msg::RemoteNextOpen => ("Pour ouvrir : open [--bind IP] [--port N] [--address ADRESSE], ou directement pair [NOM] qui ouvre et donne un jeton", "To open: open [--bind IP] [--port N] [--address ADDRESS], or pair [NAME] straight away, which opens and gives a token"),
        Msg::Folders => ("Dossiers autorisés :", "Authorized folders:"),
        Msg::NoFolder => ("Aucun dossier autorisé. /authorize [CHEMIN] en autorise un (par défaut : le dossier courant).", "No authorized folder. /authorize [PATH] authorizes one (default: the current folder)."),
        Msg::LoadUsage => ("Donne le numéro d'une session de /sessions.", "Give the number of a session from /sessions."),
    };
    match lang {
        Lang::Fr => fr,
        Lang::En => en,
    }
}

/// A whole number with the thousands separator of the language.
pub fn number(lang: Lang, value: u64) -> String {
    let digits = value.to_string();
    let separator = match lang {
        Lang::Fr => '\u{202f}',
        Lang::En => ',',
    };
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(separator);
        }
        out.push(digit);
    }
    out
}

/// An amount in dollars, with the decimal mark of the language.
pub fn dollars(lang: Lang, value: f64) -> String {
    let text = if value < 0.1 { format!("{value:.4}") } else { format!("{value:.2}") };
    match lang {
        Lang::Fr => format!("{} $", text.replace('.', ",")),
        Lang::En => format!("${text}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_follow_the_language() {
        assert_eq!(number(Lang::En, 1234567), "1,234,567");
        assert_eq!(number(Lang::Fr, 12345), "12\u{202f}345");
        assert_eq!(number(Lang::En, 999), "999");
        assert_eq!(dollars(Lang::Fr, 0.01234), "0,0123 $");
        assert_eq!(dollars(Lang::En, 1.5), "$1.50");
    }

    #[test]
    fn configured_language_wins() {
        assert_eq!(Lang::detect(Some("fr")), Lang::Fr);
        assert_eq!(Lang::detect(Some("en")), Lang::En);
    }
}
