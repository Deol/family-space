mod admin;
mod api;
mod db;
mod media;

use std::{net::SocketAddr, path::PathBuf};

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
struct Cli {
    #[arg(long)]
    root: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Initialize storage on the mounted NAS volume.
    Init,
    /// Create a member or issue another credential to an active member.
    Issue(admin::Issue),
    /// Set a member's collection access, including original access only if requested.
    Grant(admin::Grant),
    /// Revoke a token, a member, or a member's access to one collection.
    Revoke(admin::Revoke),
    /// Serve plain HTTP behind a trusted TLS reverse proxy.
    Serve {
        #[arg(long, default_value = "127.0.0.1:8080")]
        bind: SocketAddr,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let Cli { root, command } = Cli::parse();
    match command {
        Command::Init => family_core::init(&root),
        Command::Issue(args) => admin::issue(&root, args),
        Command::Grant(args) => admin::grant(&root, args),
        Command::Revoke(args) => admin::revoke(&root, args),
        Command::Serve { bind } => {
            family_core::open(&root)?;
            let listener = tokio::net::TcpListener::bind(bind).await?;
            eprintln!("Listening on {}", listener.local_addr()?);
            axum::serve(listener, api::router(root)).await?;
            Ok(())
        }
    }
}
