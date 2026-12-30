#![forbid(unsafe_code)]

use std::io;
use std::process::ExitCode;

use damla_bridge::{
    CliAction, RegistryError, SystemAppWaker, parse_cli_args, register, registration_status,
    run_native_host_loop, unregister, usage_text,
};
use damla_shared::{Database, resolve_default_db_path};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let action = match parse_cli_args(&args) {
        Ok(action) => action,
        Err(err) => {
            eprintln!("Hata: {err}\n");
            eprint!("{}", usage_text());
            return ExitCode::from(2);
        }
    };

    match action {
        CliAction::Help => {
            print!("{}", usage_text());
            ExitCode::SUCCESS
        }
        CliAction::Version => {
            println!("damla-bridge {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        CliAction::Status => {
            let status = registration_status();
            match serde_json::to_string_pretty(&status) {
                Ok(json) => {
                    println!("{json}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("durum serileştirilemedi: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        CliAction::Register { extension_id } => match register(extension_id.as_deref()) {
            Ok(report) => {
                match serde_json::to_string_pretty(&report) {
                    Ok(json) => println!("{json}"),
                    Err(_) => println!("Kayıt tamamlandı: {}", report.binary_path),
                }
                ExitCode::SUCCESS
            }
            Err(RegistryError::MissingExtensionId) => {
                eprintln!("Hata: {}\n", RegistryError::MissingExtensionId);
                eprint!("{}", usage_text());
                ExitCode::from(2)
            }
            Err(err) => {
                eprintln!("Kayıt başarısız: {err}");
                ExitCode::FAILURE
            }
        },
        CliAction::Unregister => match unregister() {
            Ok(report) => {
                match serde_json::to_string_pretty(&report) {
                    Ok(json) => println!("{json}"),
                    Err(_) => println!("Kayıtlar kaldırıldı."),
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("Kayıt kaldırma başarısız: {err}");
                ExitCode::FAILURE
            }
        },
        CliAction::RunNativeHost => run_host_mode(),
    }
}

fn run_host_mode() -> ExitCode {
    let Some(db_path) = resolve_default_db_path() else {
        eprintln!("damla-bridge: veritabanı dizini çözümlenemedi");
        return ExitCode::FAILURE;
    };

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("damla-bridge: çalışma zamanı başlatılamadı: {err}");
            return ExitCode::FAILURE;
        }
    };

    let db = match rt.block_on(Database::open(&db_path)) {
        Ok(db) => db,
        Err(err) => {
            eprintln!(
                "damla-bridge: veritabanı açılamadı ({}): {err}",
                db_path.display()
            );
            return ExitCode::FAILURE;
        }
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    let waker = SystemAppWaker::new();

    match run_native_host_loop(&mut reader, &mut writer, &db, rt.handle(), &waker) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("damla-bridge: iletişim akışı sonlandı: {err}");
            ExitCode::FAILURE
        }
    }
}
