mod apw;
use std::io::Read;
use std::process::ExitCode;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mut bytes = Vec::new();
    if matches!(args.first().map(String::as_str), Some("preview" | "apply"))
        && std::io::stdin()
            .take(apw::LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .is_err()
    {
        eprintln!("apw: input");
        return ExitCode::FAILURE;
    }
    match apw::run(&args, &bytes).await {
        Ok(result) => {
            println!("{result}");
            ExitCode::SUCCESS
        }
        Err(code) => {
            eprintln!("apw: {code}");
            ExitCode::FAILURE
        }
    }
}
