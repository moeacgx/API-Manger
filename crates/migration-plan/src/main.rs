//! stdin → stdout；只接收脱敏 JSON，不接受文件名、连接串或 apply。
use api_manger_migration_plan::{Error, dry_run_reader};
use std::io::Write;
fn run() -> Result<(), Error> {
    if std::env::args_os().skip(1).collect::<Vec<_>>() != ["dry-run"] {
        return Err(Error::Contract);
    }
    let plan = dry_run_reader(std::io::stdin().lock())?;
    let output = serde_json::to_vec_pretty(&plan).map_err(|_| Error::Contract)?;
    std::io::stdout()
        .lock()
        .write_all(&output)
        .map_err(|_| Error::Io)
}
fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(2);
    }
}
