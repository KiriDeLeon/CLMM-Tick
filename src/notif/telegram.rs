use super::*;
use anyhow::Result;
use async_trait::async_trait;
use log::{error, info};
use rand::Rng;
use std::time::Duration;
use teloxide::{prelude::*, types::ParseMode};
use tokio::time::sleep;

#[derive(Debug, Clone)]
pub struct TelegramConfig {
    pub bot_token: String,
    pub chat_id: String,
    pub enabled: bool,
    pub min_level: NotificationLevel,
    pub timeout_secs: u64,
}

impl Default for TelegramConfig {
    fn default() -> Self {
        Self {
            bot_token: String::new(),
            chat_id: String::new(),
            enabled: false,
            min_level: NotificationLevel::Important,
            timeout_secs: 30,
        }
    }
}

pub struct TelegramSender {
    config: TelegramConfig,
    bot: Bot,
}

impl TelegramSender {
    pub fn new(config: TelegramConfig) -> Self {
        let bot = Bot::new(config.bot_token.clone());
        Self { config, bot }
    }

    async fn send_message(&self, text: &str) -> Result<()> {
        if !self.config.enabled {
            return Ok(());
        }

        let delay = {
            let mut rng = rand::thread_rng();
            rng.gen_range(500..=2000)
        };
        sleep(Duration::from_millis(delay)).await;

        let chat_id = match self.config.chat_id.parse::<i64>() {
            Ok(id) => ChatId(id),
            Err(_) => {
                error!("Invalid chat_id format: {}", self.config.chat_id);
                return Err(anyhow::anyhow!("Invalid chat_id format"));
            }
        };

        match self
            .bot
            .send_message(chat_id, text)
            .parse_mode(ParseMode::MarkdownV2)
            .send()
            .await
        {
            Ok(_) => {
                info!("Telegram notification sent successfully");
                Ok(())
            }
            Err(err) => {
                error!("Failed to send Telegram notification: {:?}", err);
                Err(anyhow::anyhow!("Telegram send error: {:?}", err))
            }
        }
    }

    fn escape_markdown_v2(text: &str) -> String {
        text.replace("\\", "\\\\")
            .replace("_", "\\_")
            .replace("*", "\\*")
            .replace("[", "\\[")
            .replace("]", "\\]")
            .replace("(", "\\(")
            .replace(")", "\\)")
            .replace("~", "\\~")
            .replace("`", "\\`")
            .replace(">", "\\>")
            .replace("#", "\\#")
            .replace("+", "\\+")
            .replace("-", "\\-")
            .replace("=", "\\=")
            .replace("|", "\\|")
            .replace("{", "\\{")
            .replace("}", "\\}")
            .replace(".", "\\.")
            .replace("!", "\\!")
    }

    fn format_pubkey(&self, pubkey: &Pubkey) -> String {
        let s = pubkey.to_string();
        let escaped = Self::escape_markdown_v2(&format!("{}...{}", &s[0..4], &s[s.len() - 4..]));
        format!("`{}`", escaped)
    }

    fn format_notification(&self, notification: &NotificationType) -> String {
        match notification {
            NotificationType::SystemStart(n) => {
                let pool = Self::escape_markdown_v2(&n.pool_id.to_string());
                let wallet = Self::escape_markdown_v2(&n.wallet.to_string());
                let strategy = Self::escape_markdown_v2(&n.strategy);
                let volume = Self::escape_markdown_v2(&format!("{}", n.volume_sol));

                format!(
                    "*CLMM Started*\n\n\
                     *Pool:* `{pool}`\n\
                     *Wallet:* `{wallet}`\n\
                     *Strategy:* {strategy}\n\
                     *Volume:* `{volume}` SOL"
                )
            }

            NotificationType::SystemStop(n) => {
                let reason = Self::escape_markdown_v2(&n.reason);
                let uptime = Self::escape_markdown_v2(&format!("{}", n.uptime_mins));
                let rebalances = Self::escape_markdown_v2(&format!("{}", n.total_rebalances));
                let success_rate = Self::escape_markdown_v2(&format!("{:.1}", n.success_rate));

                format!(
                    "*CLMM Rebalancer Stopped*\n\n\
                     *Reason:* {reason}\n\
                     *Uptime:* `{uptime}`m\n\
                     *Total Rebalances:* `{rebalances}`\n\
                     *Success Rate:* `{success_rate}`%"
                )
            }

            NotificationType::PositionOpened(n) => {
                let mut message = format!(
                    "*Position Opened*\n\n*Type:* {}\n",
                    Self::escape_markdown_v2(&n.position_type)
                );

                if let Some((lower, upper)) = n.inner_ticks {
                    let lower_str = Self::escape_markdown_v2(&format!("{}", lower));
                    let upper_str = Self::escape_markdown_v2(&format!("{}", upper));
                    let range_str = Self::escape_markdown_v2(&format!("{}", upper - lower));
                    message.push_str(&format!(
                        "*Inner ticks:* `{lower_str}` to `{upper_str}` \\(`{range_str}` ticks\\)\n"
                    ));
                }
                if let Some((lower, upper)) = n.outer_ticks {
                    let lower_str = Self::escape_markdown_v2(&format!("{}", lower));
                    let upper_str = Self::escape_markdown_v2(&format!("{}", upper));
                    let range_str = Self::escape_markdown_v2(&format!("{}", upper - lower));
                    message.push_str(&format!(
                        "*Outer ticks:* `{lower_str}` to `{upper_str}` \\(`{range_str}` ticks\\)\n"
                    ));
                }
                if let Some(vol) = n.inner_volume {
                    let vol_str = Self::escape_markdown_v2(&format!("{}", vol));
                    message.push_str(&format!("*Inner Volume:* `{vol_str}` SOL\n"));
                }
                if let Some(vol) = n.outer_volume {
                    let vol_str = Self::escape_markdown_v2(&format!("{}", vol));
                    message.push_str(&format!("*Outer Volume:* `{vol_str}` SOL\n"));
                }
                let price_str = Self::escape_markdown_v2(&format!("{:.2}", n.current_price));
                message.push_str(&format!("*Current Price:* `{price_str}` SOL/USDC"));

                message
            }

            NotificationType::PositionClosed(n) => {
                let reason = Self::escape_markdown_v2(&n.reason);
                let position_type = Self::escape_markdown_v2(&n.position_type);
                let lower = Self::escape_markdown_v2(&format!("{}", n.ticks.0));
                let upper = Self::escape_markdown_v2(&format!("{}", n.ticks.1));
                let volume = Self::escape_markdown_v2(&format!("{}", n.volume_recovered));
                let lifetime = Self::escape_markdown_v2(&format!("{}", n.lifetime_mins));
                let pnl = Self::escape_markdown_v2(&format!("{:.2}", n.pnl_percent));

                format!(
                    "*Position Closed*\n\n\
                     *Reason:* {reason}\n\
                     *Type:* {position_type}\n\
                     *Closed ticks:* `{lower}` to `{upper}`\n\
                     *Volume Recovered:* `{volume}` SOL\n\
                     *Lifetime:* `{lifetime}`m\n\
                     *PnL:* `{pnl}`%"
                )
            }

            // NotificationType::RebalanceComplete(n) => {
            //     let mut message = "*Rebalance Complete*\n\n".to_string();

            //     if let (Some(old), Some(new)) = (n.old_inner_ticks, n.new_inner_ticks) {
            //         let old_lower = Self::escape_markdown_v2(&format!("{}", old.0));
            //         let old_upper = Self::escape_markdown_v2(&format!("{}", old.1));
            //         let new_lower = Self::escape_markdown_v2(&format!("{}", new.0));
            //         let new_upper = Self::escape_markdown_v2(&format!("{}", new.1));
            //         message.push_str(&format!(
            //             "*Inner:* `{old_lower}` to `{old_upper}` → `{new_lower}` to `{new_upper}`\n"
            //         ));
            //     }
            //     if let (Some(old), Some(new)) = (n.old_outer_ticks, n.new_outer_ticks) {
            //         let old_lower = Self::escape_markdown_v2(&format!("{}", old.0));
            //         let old_upper = Self::escape_markdown_v2(&format!("{}", old.1));
            //         let new_lower = Self::escape_markdown_v2(&format!("{}", new.0));
            //         let new_upper = Self::escape_markdown_v2(&format!("{}", new.1));
            //         message.push_str(&format!(
            //             "*Outer:* `{old_lower}` to `{old_upper}` → `{new_lower}` to `{new_upper}`\n"
            //         ));
            //     }

            //     let volume_str = Self::escape_markdown_v2(&format!("{}", n.total_volume));
            //     let time_str = Self::escape_markdown_v2(&format!("{}", n.time_taken_secs));
            //     message.push_str(&format!(
            //         "*Total Volume:* `{volume_str}` SOL\n*Time taken:* `{time_str}`s"
            //     ));

            //     message
            // }
            NotificationType::OutOfRange(n) => {
                let current_tick = Self::escape_markdown_v2(&format!("{}", n.current_tick));
                let position_type = Self::escape_markdown_v2(&n.position_type);
                let range_lower = Self::escape_markdown_v2(&format!("{}", n.position_range.0));
                let range_upper = Self::escape_markdown_v2(&format!("{}", n.position_range.1));
                let distance = Self::escape_markdown_v2(&format!("{}", n.distance_ticks));
                let action = Self::escape_markdown_v2(&n.action);

                format!(
                    "*Position out of range*\n\n\
                     *Current tick:* `{current_tick}`\n\
                     *{position_type} range:* `{range_lower}` to `{range_upper}`\n\
                     *Distance:* `{distance}` ticks\n\
                     *Action:* {action}"
                )
            }

            NotificationType::BackInRange(n) => {
                let current_tick = Self::escape_markdown_v2(&format!("{}", n.current_tick));
                let position_type = Self::escape_markdown_v2(&n.position_type);
                let range_lower = Self::escape_markdown_v2(&format!("{}", n.position_range.0));
                let range_upper = Self::escape_markdown_v2(&format!("{}", n.position_range.1));
                let duration_mins = Self::escape_markdown_v2(&format!(
                    "{:.1}",
                    n.out_of_range_duration_secs as f64 / 60.0
                ));

                format!(
                    "*Position back in range*\n\n\
                     *Type:* `{position_type}`\n\
                     *Current tick:* `{current_tick}`\n\
                     *{position_type} range:* `{range_lower}` to `{range_upper}`\n\
                     *Out of range duration:* `{duration_mins}` minutes"
                )
            }

            NotificationType::PriceMovement(n) => {
                let arrow = if n.change_percent > 0.0 { "UP" } else { "DOWN" };
                let old_price = Self::escape_markdown_v2(&format!("{:.2}", n.old_price));
                let new_price = Self::escape_markdown_v2(&format!("{:.2}", n.new_price));
                let change = Self::escape_markdown_v2(&format!("{:+.2}", n.change_percent));
                let time_period = Self::escape_markdown_v2(&format!("{}", n.time_period_mins));
                let impact = Self::escape_markdown_v2(&n.impact);

                format!(
                    "{arrow} *Price Movement Alert*\n\n\
                     *Old:* `{old_price}` SOL/USDC\n\
                     *New:* `{new_price}` SOL/USDC\n\
                     *Change:* `{change}`% in `{time_period}`m\n\
                     *Impact:* {impact}"
                )
            }

            NotificationType::Error(n) => {
                let error_type = Self::escape_markdown_v2(&n.error_type);
                let error_message = Self::escape_markdown_v2(&n.error_message);
                let action = Self::escape_markdown_v2(&n.action_required);

                let mut message = format!(
                    "*CRITICAL ERROR*\n\n\
                     *Type:* {error_type}\n\
                     *Error:* {error_message}\n\
                     *Action:* {action}"
                );

                if let Some(pos) = &n.position_id {
                    message.push_str(&format!("\n*Position:* {}", self.format_pubkey(pos)));
                }
                if let Some(details) = &n.details {
                    let details_escaped = Self::escape_markdown_v2(details);
                    message.push_str(&format!("\n*Details:* {details_escaped}"));
                }

                message
            }

            NotificationType::LowBalance(n) => {
                let sol_balance = Self::escape_markdown_v2(&format!("{}", n.sol_balance));
                let usdc_balance = Self::escape_markdown_v2(&format!("{}", n.usdc_balance));
                let trades_left = Self::escape_markdown_v2(&format!("{}", n.estimated_trades_left));
                let recommendation = Self::escape_markdown_v2(&n.recommendation);

                format!(
                    "*Low Balance Warning*\n\n\
                     *SOL Balance:* `{sol_balance}` SOL\n\
                     *USDC Balance:* `{usdc_balance}` USDC\n\
                     *Estimated trades left:* `{trades_left}`\n\
                     *Recommendation:* {recommendation}"
                )
            }

            NotificationType::Performance(n) => {
                let period = Self::escape_markdown_v2(&n.period);
                let start_time = Self::escape_markdown_v2(&n.start_time);
                let rebalances = Self::escape_markdown_v2(&format!("{}", n.rebalances));
                let successful = Self::escape_markdown_v2(&format!("{}", n.successful_rebalances));
                let avg_lifetime =
                    Self::escape_markdown_v2(&format!("{:.1}", n.avg_position_lifetime_mins));
                let price_min = Self::escape_markdown_v2(&format!("{:.2}", n.price_range.0));
                let price_max = Self::escape_markdown_v2(&format!("{:.2}", n.price_range.1));
                let volatility = Self::escape_markdown_v2(&format!("{:.1}", n.volatility_percent));
                let pnl = Self::escape_markdown_v2(&format!("{:+.2}", n.pnl_percent));

                format!(
                    "*{period} Performance Report*\n\n\
                     *Period:* {start_time}\n\
                     *Rebalances:* `{rebalances}` \\(`{successful}` successful\\)\n\
                     *Avg Position Lifetime:* `{avg_lifetime}`m\n\
                     *Price Range:* `{price_min}` \\- `{price_max}` SOL/USDC\n\
                     *Volatility:* `{volatility}`%\n\
                     *PnL:* `{pnl}`%"
                )
            }

            NotificationType::HedgeAdjusted(n) => {
                if n.success {
                    let from = Self::escape_markdown_v2(&format!("{:.4}", n.from_volume));
                    let to = Self::escape_markdown_v2(&format!("{:.4}", n.to_volume));
                    format!(
                        "*Hedge Adjusted*\n\n\
                         *SHORT:* `{from}` \\-\\> `{to}` SOL"
                    )
                } else {
                    let err = Self::escape_markdown_v2(n.error_message.as_deref().unwrap_or("Unknown"));
                    format!(
                        "*Hedge Failed*\n\n\
                         *Error:* {err}"
                    )
                }
            }

            NotificationType::LowVolatility(n) => {
                let current = Self::escape_markdown_v2(&format!("{:.6}", n.current_volatility));
                let avg = Self::escape_markdown_v2(&format!("{:.6}", n.average_volatility));
                let ratio = Self::escape_markdown_v2(&format!("{:.2}", n.ratio));
                format!(
                    "*Low Volatility \\- SKIP*\n\n\
                     *Current:* `{current}`\n\
                     *Average:* `{avg}`\n\
                     *Ratio:* `{ratio}`"
                )
            }
        }
    }
}

#[async_trait]
impl NotificationSender for TelegramSender {
    async fn send(&self, notification: NotificationType) -> Result<()> {
        let level = self.get_level(&notification);
        if !self.should_send(level) {
            return Ok(());
        }

        let message = self.format_notification(&notification);
        self.send_message(&message).await
    }

    fn get_level(&self, notification: &NotificationType) -> NotificationLevel {
        match notification {
            NotificationType::Error(_) | NotificationType::OutOfRange(_) => {
                NotificationLevel::Critical
            }
            NotificationType::PositionOpened(_)
            | NotificationType::PositionClosed(_)
            | NotificationType::HedgeAdjusted(_)
            | NotificationType::BackInRange(_)
            | NotificationType::LowVolatility(_) => NotificationLevel::Important,
            NotificationType::SystemStart(_) | NotificationType::SystemStop(_) => {
                NotificationLevel::Important
            }
            NotificationType::Performance(_) => NotificationLevel::Info,
            NotificationType::PriceMovement(_) | NotificationType::LowBalance(_) => {
                NotificationLevel::Debug
            }
        }
    }

    fn should_send(&self, level: NotificationLevel) -> bool {
        if !self.config.enabled {
            return false;
        }

        match (&level, &self.config.min_level) {
            (NotificationLevel::Critical, _) => true,
            (NotificationLevel::Important, NotificationLevel::Debug) => true,
            (NotificationLevel::Important, NotificationLevel::Info) => true,
            (NotificationLevel::Important, NotificationLevel::Important) => true,
            (NotificationLevel::Info, NotificationLevel::Debug) => true,
            (NotificationLevel::Info, NotificationLevel::Info) => true,
            (NotificationLevel::Debug, NotificationLevel::Debug) => true,
            _ => false,
        }
    }
}
