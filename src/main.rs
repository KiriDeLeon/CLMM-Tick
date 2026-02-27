use anyhow::Result;
use clmm_10tick::config::load_and_validate_config;
use clmm_10tick::notif::telegram::TelegramSender;
use clmm_10tick::notif::{NotificationManager, NotificationType, SystemStartNotification};
use clmm_10tick::strategy::TenTickOrchestrator;
use log::{error, info};
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signer::Signer;
use std::str::FromStr;

use std::fs::{create_dir_all, OpenOptions};
use std::io::{self, Write};

struct DualWriter {
    console: io::Stderr,
    file: std::fs::File,
}

impl DualWriter {
    fn new(log_filename: &str) -> io::Result<Self> {
        let console = io::stderr();
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(log_filename)?;

        Ok(DualWriter { console, file })
    }
}

impl Write for DualWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.console.write_all(buf)?;
        self.file.write_all(buf)?;
        self.file.flush()?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.console.flush()?;
        self.file.flush()?;
        Ok(())
    }
}

fn init_logs() {
    create_dir_all("logs").expect("Failed to create logs directory");

    let timestamp = chrono::Utc::now().format("%Y-%m-%d_%H-%M-%S");
    let log_filename = format!("logs/10tick_{}.log", timestamp);

    let dual_writer = DualWriter::new(&log_filename).expect("Failed to create dual writer");

    env_logger::Builder::from_default_env()
        .target(env_logger::Target::Pipe(Box::new(dual_writer)))
        .filter_level(log::LevelFilter::Info)
        .format(|buf, record| {
            writeln!(
                buf,
                "[{}] {} - {}",
                chrono::Utc::now().format("%Y-%m-%d %H:%M:%S UTC"),
                record.level(),
                record.args()
            )
        })
        .init();

    println!(
        "Dual logging initialized (console + file: {})",
        log_filename
    );
    info!("Logging session started");
}

async fn start_10tick_strategy(
    pool_id: &Pubkey,
    rpc_url: &str,
    config: &clmm_10tick::config::Config,
    wallet: &solana_sdk::signature::Keypair,
    notification_manager: NotificationManager,
) -> Result<()> {
    info!(
        "Clmm: Boot pool: {} wallet: {} sol volume: {}",
        pool_id,
        wallet.pubkey(),
        config.volume()
    );

    let hedge_url = config.get_hedge_config().and_then(|h| {
        if h.enabled {
            info!("Clmm: Hedge enabled: {}", h.url);
            Some(h.url.clone())
        } else {
            None
        }
    });

    let predictor_config = config.get_predictor_config().and_then(|p| {
        if p.enabled {
            info!("Clmm: Predictor enabled: {}", p.api_url);
            Some(p.clone())
        } else {
            None
        }
    });

    let mut orchestrator = TenTickOrchestrator::new(
        *pool_id,
        rpc_url.to_string(),
        notification_manager,
        config.volume(),
        config.tick_range(),
        config.hold_blocks(),
        config.balance_config().balance_buffer,
        config.priority_fee_lamports(),
        config.balance_config().buffer_solana_tx,
        hedge_url,
        predictor_config,
        Some("logs".to_string()), 
    );

    let start_notification = NotificationType::SystemStart(SystemStartNotification {
        pool_id: *pool_id,
        wallet: wallet.pubkey(),
        volume_sol: config.volume(),
        strategy: format!("tick_range={} hold_blocks={}", config.tick_range(), config.hold_blocks()),
    });

    match orchestrator
        .notification_manager
        .send(start_notification)
        .await
    {
        Ok(_) => info!("Clmm: nofit sent successs"),
        Err(e) => {
            error!("Clmm: Failed send notif: {}", e);
        }
    }

    match orchestrator.run_main_loop(wallet).await {
        Ok(_) => info!("Clmm: Strategy completed"),
        Err(e) => {
            error!("Clmm: Strategy failed: {}", e);
            return Err(e);
        }
    }

    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    init_logs();

    let config = load_and_validate_config("Config.yaml")?;
    let wallet = config.create_keypair()?;

    let pool_id = Pubkey::from_str(config.pool_id())?;

    let mut notification_manager = NotificationManager::new();

    if let Some(telegram_config) = config.get_telegram_config() {
        info!("Clmm: Telegram notif on");
        let telegram_sender = TelegramSender::new(telegram_config);
        notification_manager.add_sender(Box::new(telegram_sender));
    } else {
        info!("Clmm: notif off");
    }

    start_10tick_strategy(
        &pool_id,
        config.rpc_url(),
        &config,
        &wallet,
        notification_manager,
    )
    .await?;

    Ok(())
}
