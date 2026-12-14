//! The blazify binary: finds the data folder, starts the engine and opens the window.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::env::VarError;
use std::process::ExitCode;

use blazify_engine::{Engine, SoloistApiKey};
use blazify_model::ClientId;
use directories::ProjectDirs;
use gpui::App;

/// The folder name under the system's application data folder.
const APP_FOLDER: &str = "blazify";
/// The environment variable a Soloist API key is taken from. Blazify moves
/// the key into the keychain, so the variable is needed for one start only.
const SOLOIST_API_KEY_VARIABLE: &str = "SOLOIST_API_KEY";
/// The client id set at build time through `BLAZIFY_CLIENT_ID`, when there was one.
const BUILT_IN_CLIENT_ID: Option<&str> = option_env!("BLAZIFY_CLIENT_ID");

fn main() -> ExitCode {
    #[cfg(windows)]
    let _children_end_with_blazify = match job_that_ends_with_this_process() {
        Ok(job) => Some(job),
        Err(error) => {
            eprintln!("blazify: Soloist may outlive this window, the job object failed: {error}");
            None
        }
    };
    let built_in_client_id = match BUILT_IN_CLIENT_ID.map(ClientId::parse).transpose() {
        Ok(client_id) => client_id,
        Err(error) => {
            eprintln!("blazify: this build carries a bad BLAZIFY_CLIENT_ID: {error}");
            return ExitCode::FAILURE;
        }
    };
    let Some(directories) = ProjectDirs::from("", "", APP_FOLDER) else {
        eprintln!("blazify: no home folder found, so there is no place for the library");
        return ExitCode::FAILURE;
    };
    let data_folder = directories.data_dir();
    if let Err(error) = std::fs::create_dir_all(data_folder) {
        eprintln!("blazify: cannot create {}: {error}", data_folder.display());
        return ExitCode::FAILURE;
    }
    let new_soloist_api_key = match std::env::var(SOLOIST_API_KEY_VARIABLE) {
        Err(VarError::NotPresent) => None,
        Err(VarError::NotUnicode(_)) => {
            eprintln!("blazify: {SOLOIST_API_KEY_VARIABLE} is not valid text");
            return ExitCode::FAILURE;
        }
        Ok(text) => match SoloistApiKey::parse(&text) {
            Ok(api_key) => Some(api_key),
            Err(error) => {
                eprintln!("blazify: {SOLOIST_API_KEY_VARIABLE} is not usable: {error}");
                return ExitCode::FAILURE;
            }
        },
    };
    let engine = match Engine::start(data_folder, new_soloist_api_key.as_ref()) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("blazify: {error}");
            return ExitCode::FAILURE;
        }
    };
    gpui_platform::application()
        .with_assets(blazify_ui::Assets)
        .run(move |cx: &mut App| blazify_ui::open(engine, built_in_client_id, cx));
    ExitCode::SUCCESS
}

/// Puts this process in a job that Windows ends when its last handle closes,
/// which happens when Blazify exits in any way, crashes included. Child
/// processes, Soloist and the webview, join the job and end with it.
///
/// # Errors
///
/// Fails when Windows refuses to create or join the job.
#[cfg(windows)]
fn job_that_ends_with_this_process() -> Result<win32job::Job, win32job::JobError> {
    let mut limits = win32job::ExtendedLimitInfo::new();
    limits.limit_kill_on_job_close();
    let job = win32job::Job::create_with_limit_info(&limits)?;
    job.assign_current_process()?;
    Ok(job)
}
