pub mod telegram;

use anyhow::Result;
use async_trait::async_trait;
use solana_sdk::pubkey::Pubkey;

#[derive(Debug, Clone, PartialEq)]
pub enum NotificationLevel {
    Critical,
    Important,
    Info,
    Debug,
}

#[derive(Debug, Clone)]
pub enum NotificationType {
    SystemStart(SystemStartNotification),
    SystemStop(SystemStopNotification),
    PositionOpened(PositionNotification),
    PositionClosed(PositionClosedNotification),
    // RebalanceComplete(RebalanceNotification),
    OutOfRange(OutOfRangeNotification),
    BackInRange(BackInRangeNotification),
    PriceMovement(PriceMovementNotification),
    Error(ErrorNotification),
    LowBalance(LowBalanceNotification),
    Performance(PerformanceNotification),
    HedgeAdjusted(HedgeNotification),
    LowVolatility(LowVolatilityNotification),
}

#[derive(Debug, Clone)]
pub struct SystemStartNotification {
    pub pool_id: Pubkey,
    pub wallet: Pubkey,
    pub volume_sol: f64,
    pub strategy: String,
}

#[derive(Debug, Clone)]
pub struct SystemStopNotification {
    pub reason: String,
    pub uptime_mins: u64,
    pub total_rebalances: u64,
    pub success_rate: f64,
}

#[derive(Debug, Clone)]
pub struct PositionNotification {
    pub position_type: String,

    pub inner_ticks: Option<(i32, i32)>,
    pub outer_ticks: Option<(i32, i32)>,
    pub inner_volume: Option<f64>,
    pub outer_volume: Option<f64>,
    pub current_price: f64,
}

#[derive(Debug, Clone)]
pub struct PositionClosedNotification {
    pub position_type: String,
    pub reason: String,

    pub ticks: (i32, i32),
    pub volume_recovered: f64,
    pub lifetime_mins: u64,
    pub pnl_percent: f64,
}

#[derive(Debug, Clone)]
pub struct RebalanceNotification {
    pub old_inner_ticks: Option<(i32, i32)>,
    pub new_inner_ticks: Option<(i32, i32)>,
    pub old_outer_ticks: Option<(i32, i32)>,
    pub new_outer_ticks: Option<(i32, i32)>,
    pub total_volume: f64,
    pub time_taken_secs: u64,
}

#[derive(Debug, Clone)]
pub struct OutOfRangeNotification {
    pub current_tick: i32,
    pub position_range: (i32, i32),
    pub position_type: String,
    pub distance_ticks: i32,
    pub action: String,
}

#[derive(Debug, Clone)]
pub struct BackInRangeNotification {
    pub current_tick: i32,
    pub position_range: (i32, i32),
    pub position_type: String,
    pub out_of_range_duration_secs: u64,
}

#[derive(Debug, Clone)]
pub struct PriceMovementNotification {
    pub old_price: f64,
    pub new_price: f64,
    pub change_percent: f64,
    pub time_period_mins: u64,
    pub impact: String,
}

#[derive(Debug, Clone)]
pub struct ErrorNotification {
    pub error_type: String,
    pub error_message: String,
    pub position_id: Option<Pubkey>,
    pub action_required: String,
    pub details: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LowBalanceNotification {
    pub sol_balance: f64,
    pub usdc_balance: f64,
    pub estimated_trades_left: u32,
    pub recommendation: String,
}

#[derive(Debug, Clone)]
pub struct PerformanceNotification {
    pub period: String,
    pub start_time: String,
    pub rebalances: u64,
    pub successful_rebalances: u64,
    pub avg_position_lifetime_mins: f64,
    pub price_range: (f64, f64),
    pub volatility_percent: f64,
    pub pnl_percent: f64,
}

#[derive(Debug, Clone)]
pub struct HedgeNotification {
    pub success: bool,
    pub from_volume: f64,
    pub to_volume: f64,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LowVolatilityNotification {
    pub current_volatility: f64,
    pub average_volatility: f64,
    pub ratio: f64,
}

#[async_trait]
pub trait NotificationSender: Send + Sync {
    async fn send(&self, notification: NotificationType) -> Result<()>;
    fn get_level(&self, notification: &NotificationType) -> NotificationLevel;
    fn should_send(&self, level: NotificationLevel) -> bool;
}

pub struct NotificationManager {
    senders: Vec<Box<dyn NotificationSender>>,
}

impl NotificationManager {
    pub fn new() -> Self {
        Self {
            senders: Vec::new(),
        }
    }

    pub fn add_sender(&mut self, sender: Box<dyn NotificationSender>) {
        self.senders.push(sender);
    }

    pub async fn send(&self, notification: NotificationType) -> Result<()> {
        for sender in &self.senders {
            let level = sender.get_level(&notification);
            if sender.should_send(level) {
                if let Err(e) = sender.send(notification.clone()).await {
                    log::warn!("Failed to send notification: {}", e);
                }
            }
        }
        Ok(())
    }
}
