use embed_manifest::manifest::{DpiAwareness, ExecutionLevel};
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    slint_build::compile_with_config(
        "ui/app.slint",
        slint_build::CompilerConfiguration::new().with_style("fluent-dark".into()),
    )
    .expect("compile ui/app.slint");

    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let v = std::env::var("CARGO_PKG_VERSION").unwrap();
        let parts: Vec<&str> = v.split(['.', '-']).take(3).collect();
        let comma = format!("{},{},{},0", parts[0], parts[1], parts[2]);
        embed_resource::compile(
            "soplon.rc",
            [
                format!("SOPLON_VERSION=\"{v}\""),
                format!("SOPLON_VERSION_COMMA={comma}"),
            ],
        )
        .manifest_required()
        .expect("compile soplon.rc");
        println!("cargo:rerun-if-changed=soplon.rc");
        println!("cargo:rerun-if-changed=ui/icon.ico");

        // Runs as the user; the app offers to restart elevated when needed.
        embed_manifest(
            new_manifest("Soplon")
                .requested_execution_level(ExecutionLevel::AsInvoker)
                .dpi_awareness(DpiAwareness::PerMonitorV2),
        )
        .expect("embed manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
