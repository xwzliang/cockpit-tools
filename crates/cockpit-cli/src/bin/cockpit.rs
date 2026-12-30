#[tokio::main]
async fn main() {
    let code = cockpit_cli::run_with_exit_code().await;
    std::process::exit(code);
}
