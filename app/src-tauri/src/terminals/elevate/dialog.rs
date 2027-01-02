//! Draggy's own question before a command runs as administrator. Each system gets a dialog that belongs to Draggy's
//! window, answers no to Enter and the space bar, and closes when the run is stopped. The page has no part in it.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::open;
#[cfg(target_os = "macos")]
pub use macos::open;
#[cfg(windows)]
pub use windows::open;

use std::sync::{Arc, LazyLock};

use draggy_tools::spawn::CancelToken;
use tokio::sync::{Mutex, OwnedMutexGuard, oneshot};

/// Which administrator run may ask and run. The others wait until it has ended or the user has said no.
static TURN: LazyLock<Arc<Mutex<()>>> = LazyLock::new(Arc::default);

/// Held by the one administrator run from its dialog until it has ended.
pub type Turn = OwnedMutexGuard<()>;

/// What an open dialog still has to answer. Dropping it is a no, so a dialog keeps it until it has left the screen.
pub struct Question {
    turn: Turn,
    answer: oneshot::Sender<Turn>,
}

impl Question {
    /// The user pressed Run.
    pub fn yes(self) {
        let _ = self.answer.send(self.turn);
    }

    /// Whether the run was stopped, so that the dialog has to close.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn is_given_up(&self) -> bool {
        self.answer.is_closed()
    }

    /// Resolves once the run was stopped.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub async fn given_up(&mut self) {
        self.answer.closed().await;
    }
}

/// The turn of a run whose dialog, opened by `ask` once no other run has the turn, was answered with Run. None for any
/// other answer and for a run that is stopped meanwhile: a later Run in its dialog then has nobody to tell.
pub async fn agreed(ask: impl FnOnce(Question), cancel: &CancelToken) -> Option<Turn> {
    let answered = async {
        let turn = Arc::clone(&TURN).lock_owned().await;
        let (answer, answered) = oneshot::channel();
        ask(Question { turn, answer });
        answered.await.ok()
    };
    tokio::select! {
        biased;
        () = cancel.cancelled() => None,
        turn = answered => turn,
    }
}

/// The fixed texts of the dialog and, on macOS, of the system's password window after it.
pub struct Words {
    pub question: &'static str,
    pub folder: &'static str,
    pub run: &'static str,
    pub cancel: &'static str,
    pub password: &'static str,
}

pub fn words(language: &str) -> Words {
    match language {
        "fr" => Words {
            question: "Exécuter cette commande en tant qu'administrateur ? Le système vous demandera ensuite de confirmer.",
            folder: "Dossier :",
            run: "Exécuter",
            cancel: "Annuler",
            password: "Draggy veut exécuter en tant qu'administrateur la commande que vous venez d'accepter.",
        },
        "es" => Words {
            question: "¿Ejecutar este comando como administrador? Después el sistema te pedirá que lo confirmes.",
            folder: "Carpeta:",
            run: "Ejecutar",
            cancel: "Cancelar",
            password: "Draggy quiere ejecutar como administrador el comando que acabas de aceptar.",
        },
        "ru" => Words {
            question: "Выполнить эту команду от имени администратора? Затем система попросит вас подтвердить это.",
            folder: "Папка:",
            run: "Выполнить",
            cancel: "Отмена",
            password: "Draggy хочет выполнить от имени администратора команду, на которую вы только что согласились.",
        },
        _ => Words {
            question: "Run this command as administrator? The system will then ask you to confirm.",
            folder: "Folder:",
            run: "Run",
            cancel: "Cancel",
            password: "Draggy wants to run the command you just agreed to as administrator.",
        },
    }
}
