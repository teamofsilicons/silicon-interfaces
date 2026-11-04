use clap::Parser;
#[derive(Parser)]
#[command(version, about = "Discover published Silicon Interfaces")]
struct Args {
    #[arg(
        long,
        env = "INTERFACES_API_URL",
        default_value = "https://api.interfaces.teamofsilicons.com"
    )]
    api_url: String,
    #[command(subcommand)]
    command: Command,
}
#[derive(clap::Subcommand)]
enum Command {
    /// List published interfaces.
    List {
        /// Maximum results per page (1–100, default 50).
        #[arg(long, default_value_t = 50)]
        limit: u8,
        /// Number of results to skip (0–100000).
        #[arg(long, default_value_t = 0)]
        offset: u32,
    },
    /// Show one published interface.
    Show { interface_id: String },
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let path = match args.command {
        Command::List { limit, offset } => format!("interfaces?limit={limit}&offset={offset}"),
        Command::Show { interface_id } => format!("interfaces/{interface_id}"),
    };
    let result = silicon_interfaces_client::Client::new(&args.api_url)
        .request(reqwest::Method::GET, &path, None, None, None)
        .await?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
