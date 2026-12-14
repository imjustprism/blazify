//! Embeds the app icon into the Windows executable, as resource 1, the one
//! gpui loads for the window and the taskbar.

use embed_resource::CompilationResult;

/// The resource script that names the icon.
const RESOURCE_FILE: &str = "assets/blazify.rc";
/// The icon the resource script names.
const ICON_FILE: &str = "assets/icon.ico";

fn main() -> Result<(), CompilationResult> {
    println!("cargo::rerun-if-changed={ICON_FILE}");
    match embed_resource::compile(RESOURCE_FILE, embed_resource::NONE) {
        CompilationResult::NotAttempted(reason) => {
            println!("cargo::warning=the app icon is not embedded: {reason}");
            Ok(())
        }
        result @ (CompilationResult::NotWindows
        | CompilationResult::Ok
        | CompilationResult::Failed(_)) => result.manifest_required(),
    }
}
