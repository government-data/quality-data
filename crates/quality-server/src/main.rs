//! quality-server — the quality module's composition root (decision 0107).
//!
//! The binary's commands, dispatched from the first argument:
//!
//!   * `serve` (the default when no argument is given) — migrate the
//!     module's database and serve (see [`serve`]).
//!   * `openapi` — print the module's OpenAPI document.
//!   * `quality rules lint | explain | tidy | format` — the rule language on local
//!     files, against their mappings (see [`quality`]).
//!   * `quality rules basic --repo DIR` — every mapped field's basic rules
//!     in an entity's configuration repository (see [`quality_basic`]).
//!   * `quality catalog import` — a dataset's mapping and rules into the
//!     catalog (see [`quality_catalog`]).

mod access;
mod background;
#[cfg(test)]
mod catalog_dolt_tests;
mod catalog_wiring;
mod config;
mod config_release_wiring;
#[cfg(test)]
mod config_stages_tests;
mod configuration_api;
mod configuration_decide;
mod converter_wiring;
mod core;
mod database;
mod events_wiring;
mod file_events_api;
#[cfg(test)]
mod files_lab;
mod grants_wiring;
mod job_compiler;
mod lake_files_wiring;
mod lake_wiring;
mod language;
mod layers_wiring;
mod locations_wiring;
mod metrics_port;
mod metrics_wiring;
mod modules;
mod notices_wiring;
mod orchestrator_wiring;
mod owners;
mod people;
mod platform_sync;
mod quality;
mod quality_basic;
mod quality_catalog;
mod routes;
mod runners;
mod seed_api;
mod serve;

/// The module's version, as its package is published (`version.txt`).
pub(crate) const VERSION: &str = include_str!("../../../version.txt").trim_ascii();

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        // The error's Display, a message an operator can act on, and a
        // non-zero exit so the container's supervisor sees the failure.
        eprintln!("quality-server: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    match std::env::args().nth(1).as_deref() {
        Some("serve") | None => serve::serve().await,
        Some("quality") if std::env::args().nth(2).as_deref() == Some("catalog") => {
            quality_catalog::run().await
        }
        Some("quality")
            if std::env::args().nth(2).as_deref() == Some("rules")
                && std::env::args().nth(3).as_deref() == Some("basic") =>
        {
            quality_basic::run()
        }
        Some("quality") => quality::run(),
        // Needs no database: the web's `gen:api` pipes it into the
        // TypeScript client generator.
        Some("openapi") => {
            let doc = modules::registry().openapi(
                utoipa::openapi::OpenApiBuilder::new()
                    .info(
                        utoipa::openapi::InfoBuilder::new()
                            .title("quality")
                            .version(VERSION)
                            .build(),
                    )
                    .build(),
            );
            println!("{}", doc.to_pretty_json()?);
            Ok(())
        }
        Some(other) => {
            eprintln!(
                "quality-server: unknown command {other:?}\n\n\
                 Commands:\n  \
                 serve            Migrate the module's database and serve (default)\n  \
                 openapi          Print the OpenAPI spec (for client generation)\n  \
                 quality rules lint|explain FILE... --mapping FILE... [--type FIELD=email] \
                 [--lang es|en]\n  \
                 quality rules basic --repo DIR [--check] [--every-field]\n  \
                 quality catalog import --mapping FILE RULES... [--author \"Name <email>\"]"
            );
            Err("unknown command".into())
        }
    }
}

/// Install the logs (`logging`, decision 0026): JSON or `LOG_FORMAT=pretty`,
/// filtered by `RUST_LOG` (default `info`). The `openapi` command skips it
/// so its stdout carries only the document.
fn init_tracing() {
    logging::init("quality");
}
