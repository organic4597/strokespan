use anyhow::Result;
use clap::{Parser, Subcommand};
use std::{io::BufRead, net::SocketAddr, path::PathBuf};
use strokespan_center::{Center, load_key};

#[derive(Parser)]
#[command(about = "StrokeSpan login and direct-session authorization center")]
struct Options {
    #[arg(long, default_value = "strokespan-center.sqlite")]
    database: PathBuf,
    #[arg(long, default_value = "strokespan-center.key")]
    key: PathBuf,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    AddUser {
        email: String,
        #[arg(long)]
        password_stdin: bool,
    },
    Serve {
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
        #[arg(long)]
        releases_dir: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = Options::parse();
    let key = load_key(&options.key)?;
    match options.command {
        Command::AddUser {
            email,
            password_stdin,
        } => {
            let center = Center::open(&options.database, &key)?;
            let password = if password_stdin {
                let mut line = String::new();
                std::io::stdin().lock().read_line(&mut line)?;
                line.trim_end_matches(['\r', '\n']).to_owned()
            } else {
                rpassword::prompt_password("New password (minimum 8 bytes): ")?
            };
            center.add_user(&email, &password)?;
            println!("Account created.");
        }
        Command::Serve {
            listen,
            releases_dir,
        } => {
            let center = Center::open_with_releases(&options.database, &key, releases_dir)?;
            eprintln!(
                "Login center listening on {listen}; terminate public HTTPS at a reverse proxy."
            );
            let socket = tokio::net::TcpListener::bind(listen).await?;
            axum::serve(socket, center.router())
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await?;
        }
    }
    Ok(())
}
