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
    ReviewOk,
    ReviewRemarks,
    NoSkills,
}

pub fn t(lang: Lang, msg: Msg) -> &'static str {
    let (fr, en) = match msg {
        Msg::Help => (
            "Commandes :\n  /new          nouvelle session\n  /sessions     liste des sessions\n  /load N       ouvre la session numéro N de la liste\n  /remove       supprime la session courante\n  /go           lance le travail sur les messages en attente\n  /retire N     retire le message en attente numéro N\n  /mode [plan|auto]  change de mode de travail\n  /stop         interrompt le travail en cours\n  /cout         coût de la session\n  /skills       liste des skills ; /nom-du-skill en lance un\n  /aide         cette liste\n  /quit         quitte l'écran (le service continue)",
            "Commands:\n  /new          new session\n  /sessions     list sessions\n  /load N       open session number N of the list\n  /remove       delete the current session\n  /go           start the work on the queued messages\n  /unqueue N    remove queued message number N\n  /mode [plan|auto]  change the working mode\n  /stop         interrupt the work in progress\n  /cost         cost of the session\n  /skills       list the skills; /skill-name starts one\n  /help         this list\n  /quit         leave this screen (the service keeps running)",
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
        Msg::NoSession => ("Pas de session ouverte : écris un message pour en commencer une.", "No open session: write a message to start one."),
        Msg::SessionOpened => ("session", "session"),
        Msg::SessionRemoved => ("Session supprimée.", "Session deleted."),
        Msg::NewSession => ("Nouvelle session au prochain message.", "A new session starts with your next message."),
        Msg::UnknownCommand => ("Commande inconnue. /aide pour la liste.", "Unknown command. /help for the list."),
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
        Msg::ReviewOk => ("relecture : accord", "review: approved"),
        Msg::ReviewRemarks => ("relecture : à reprendre", "review: changes asked"),
        Msg::NoSkills => ("Aucun skill.", "No skill."),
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
