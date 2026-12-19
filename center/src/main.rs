use anyhow::{Result, ensure};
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
    SetPassword {
        account: String,
        #[arg(long)]
        password_stdin: bool,
    },
    ListUsers,
    RemoveUser {
        account: String,
    },
    ListDevices {
        account: String,
    },
    SetAdmin {
        account: String,
        #[arg(long, default_value_t = true)]
        admin: bool,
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
    if matches!(
        &options.command,
        Command::SetPassword { .. }
            | Command::ListUsers
            | Command::ListDevices { .. }
            | Command::RemoveUser { .. }
            | Command::SetAdmin { .. }
    ) {
        ensure!(options.database.is_file(), "database does not exist");
        ensure!(options.key.is_file(), "signing key does not exist");
    }
    let key = load_key(&options.key)?;
    match options.command {
        Command::AddUser {
            email,
            password_stdin,
        } => {
            let center = Center::open(&options.database, &key)?;
            let password = read_password(password_stdin)?;
            center.add_user(&email, &password)?;
            println!("Account created.");
        }
        Command::SetPassword {
            account,
            password_stdin,
        } => {
            let center = Center::open(&options.database, &key)?;
            center.set_password(&account, &read_password(password_stdin)?)?;
            println!("Password changed. Existing account logins have been revoked.");
        }
        Command::ListUsers => {
            let center = Center::open(&options.database, &key)?;
            println!("{}", serde_json::to_string_pretty(&center.list_users()?)?);
        }
        Command::RemoveUser { account } => {
            let center = Center::open(&options.database, &key)?;
            center.remove_user(&account)?;
            println!("Account and its device registrations and logins removed.");
        }
        Command::SetAdmin { account, admin } => {
            let center = Center::open(&options.database, &key)?;
            center.set_admin(&account, admin)?;
            println!("Admin role updated (admin={admin}).");
        }
        Command::ListDevices { account } => {
            let center = Center::open(&options.database, &key)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&center.list_devices(&account)?)?
            );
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
            let log_cleanup = center.clone();
            tokio::spawn(async move {
                let mut timer = tokio::time::interval(std::time::Duration::from_secs(3600));
                timer.tick().await;
                loop {
                    timer.tick().await;
                    if let Err(err) = log_cleanup.prune_account_logs() {
                        eprintln!("center: account log cleanup failed: {err}");
                    }
                }
            });
            axum::serve(socket, center.router())
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await?;
        }
    }
    Ok(())
}

fn read_password(password_stdin: bool) -> Result<String> {
    if password_stdin {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        Ok(line.trim_end_matches(['\r', '\n']).to_owned())
    } else {
        Ok(rpassword::prompt_password(
            "New password (minimum 8 bytes): ",
        )?)
    }
}
