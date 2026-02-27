use anyhow::Result;
use chrono::{DateTime, Utc};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

pub struct CsvLogger {
    file: Mutex<File>,
}

#[derive(Debug, Clone)]
pub enum CsvEvent {
    LpOpened {
        sol_balance: f64,
        wsol_balance: f64,
        usdc_balance: f64,
        tick_lower: i32,
        tick_upper: i32,
        sol_deposited: f64,
        usdc_deposited: f64,
    },
    LpClosed {
        sol_balance: f64,
        wsol_balance: f64,
        usdc_balance: f64,
        sol_withdrawn: f64,
        usdc_withdrawn: f64,
    },
    HedgeOpened {
        price: f64,
        volume: f64,
    },
    HedgeAdjusted {
        price: f64,
        from_volume: f64,
        to_volume: f64,
    },
    HedgeClosed {
        price: f64,
        volume: f64,
    },
}

impl CsvLogger {
    pub fn new(log_dir: &str) -> Result<Self> {
        std::fs::create_dir_all(log_dir)?;

        let timestamp = Utc::now().format("%Y-%m-%d_%H-%M-%S");
        let filename = format!("{}/trades_{}.csv", log_dir, timestamp);

        let file_exists = Path::new(&filename).exists();
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&filename)?;

        let logger = Self {
            file: Mutex::new(file),
        };

        if !file_exists {
            logger.write_header()?;
        }

        Ok(logger)
    }

    fn write_header(&self) -> Result<()> {
        let mut file = self.file.lock().unwrap();
        writeln!(
            file,
            "timestamp,event,sol_balance,wsol_balance,usdc_balance,price,volume,from_volume,to_volume,tick_lower,tick_upper,sol_amount,usdc_amount"
        )?;
        file.flush()?;
        Ok(())
    }

    pub fn log(&self, event: CsvEvent) -> Result<()> {
        let timestamp: DateTime<Utc> = Utc::now();
        let ts_str = timestamp.format("%Y-%m-%d %H:%M:%S").to_string();

        let line = match event {
            CsvEvent::LpOpened {
                sol_balance,
                wsol_balance,
                usdc_balance,
                tick_lower,
                tick_upper,
                sol_deposited,
                usdc_deposited,
            } => {
                format!(
                    "{},lp_opened,{:.6},{:.6},{:.2},,,,,{},{},{:.6},{:.2}",
                    ts_str, sol_balance, wsol_balance, usdc_balance, tick_lower, tick_upper, sol_deposited, usdc_deposited
                )
            }
            CsvEvent::LpClosed {
                sol_balance,
                wsol_balance,
                usdc_balance,
                sol_withdrawn,
                usdc_withdrawn,
            } => {
                format!(
                    "{},lp_closed,{:.6},{:.6},{:.2},,,,,,,{:.6},{:.2}",
                    ts_str, sol_balance, wsol_balance, usdc_balance, sol_withdrawn, usdc_withdrawn
                )
            }
            CsvEvent::HedgeOpened { price, volume } => {
                format!(
                    "{},hedge_opened,,,,{:.2},{:.6},,,,,,",
                    ts_str, price, volume
                )
            }
            CsvEvent::HedgeAdjusted {
                price,
                from_volume,
                to_volume,
            } => {
                format!(
                    "{},hedge_adjusted,,,,{:.2},,{:.6},{:.6},,,,",
                    ts_str, price, from_volume, to_volume
                )
            }
            CsvEvent::HedgeClosed { price, volume } => {
                format!(
                    "{},hedge_closed,,,,{:.2},{:.6},,,,,,",
                    ts_str, price, volume
                )
            }
        };

        let mut file = self.file.lock().unwrap();
        writeln!(file, "{}", line)?;
        file.flush()?;
        Ok(())
    }
}
