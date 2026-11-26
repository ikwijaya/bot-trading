use async_trait::async_trait;
use serde_json::{json, Value};

use crate::core::domain::{
    BotConfig, BotState, DomainError, IdxLotSizing, OrderSide, StockBrokerConfig,
    StockBrokerProvider, StockMarketKind, StockOrderFill, StockOrderRequest,
    StockPortfolioSnapshot, StockPosition,
};
use crate::core::ports::{ClockPort, StateStorePort, StockBrokerPort};
use crate::core::risk::calculate_idx_lot_sizing;

/// Builds the JSON payload and endpoint path for an external stock broker (`Alpaca`, `Ibkr`, `IdxWebhook`).
///
/// # How to use
/// Pure helper used by [`HttpStockBrokerAdapter`] to construct vendor-specific order payloads.
pub fn build_external_broker_order_payload(
    provider: StockBrokerProvider,
    req: &StockOrderRequest,
    sizing: &IdxLotSizing,
) -> (&'static str, Value) {
    let side_str = match req.side {
        OrderSide::Buy => "buy",
        OrderSide::Sell => "sell",
    };

    match provider {
        StockBrokerProvider::Alpaca => (
            "/v2/orders",
            json!({
                "symbol": sizing.symbol,
                "qty": sizing.shares.to_string(),
                "side": side_str,
                "type": "market",
                "time_in_force": "day"
            }),
        ),
        StockBrokerProvider::Ibkr => (
            "/v1/api/iserver/account/orders",
            json!({
                "orders": [{
                    "ticker": sizing.symbol,
                    "side": match req.side { OrderSide::Buy => "BUY", OrderSide::Sell => "SELL" },
                    "quantity": sizing.shares,
                    "orderType": "MKT",
                    "tif": "DAY"
                }]
            }),
        ),
        StockBrokerProvider::IdxWebhook | StockBrokerProvider::PaperIdx => (
            "/api/v1/idx/orders",
            json!({
                "market": "BEI_IDX",
                "symbol": sizing.symbol,
                "side": match req.side { OrderSide::Buy => "BUY", OrderSide::Sell => "SELL" },
                "lots": sizing.lots,
                "shares": sizing.shares,
                "price_per_share": sizing.price_per_share,
                "currency": sizing.currency,
                "estimated_fee": sizing.broker_fee,
                "stop_loss": req.stop_loss,
                "take_profit": req.take_profit
            }),
        ),
    }
}

/// Formats the current [`StockPortfolioSnapshot`] (IDR for BEI/IDX & USD for Global stocks) into a report.
pub fn format_stock_portfolio_report(
    broker_cfg: &StockBrokerConfig,
    snap: &StockPortfolioSnapshot,
) -> String {
    let mut out = format!(
        "=== Portofolio Saham (BEI/IDX & Global Equity) ===\n\
         Broker Provider  : {} (1 Lot BEI = {} lembar | Fee Beli: {:.2}% | Fee Jual: {:.2}%)\n\
         Saldo Kas IDR    : Rp {:.0} (Realized PnL IDR: {:+.0})\n\
         Saldo Kas USD    : ${:.2} (Realized PnL USD: {:+.2})\n\n\
         [Kepemilikan Saham Aktif ({})]\n",
        broker_cfg.provider,
        broker_cfg.lot_size_shares,
        broker_cfg.idx_buy_fee_pct * 100.0,
        broker_cfg.idx_sell_fee_pct * 100.0,
        snap.cash_idr,
        snap.realized_pnl_idr,
        snap.cash_usd,
        snap.realized_pnl_usd,
        snap.positions.len()
    );

    if snap.positions.is_empty() {
        out.push_str("  (Belum ada kepemilikan saham di portofolio)\n");
    } else {
        for p in &snap.positions {
            let cur_prefix = if p.market == StockMarketKind::Idx {
                "Rp "
            } else {
                "$"
            };
            out.push_str(&format!(
                "  • {} ({:?}) | {} Lot ({} lbr) | Avg={}{:.2} | Last={}{:.2} | uPnL={}{:+.2} | SL={:?} | TP={:?}\n",
                p.symbol,
                p.market,
                p.lots,
                p.shares,
                cur_prefix,
                p.avg_entry_price,
                cur_prefix,
                p.last_price,
                cur_prefix,
                p.unrealized_pnl,
                p.stop_loss,
                p.take_profit
            ));
        }
    }

    out.push_str("\n[Riwayat Order Saham Terakhir]\n");
    if snap.recent_fills.is_empty() {
        out.push_str("  (Belum ada riwayat transaksi saham)\n");
    } else {
        let start = snap.recent_fills.len().saturating_sub(5);
        for f in &snap.recent_fills[start..] {
            out.push_str(&format!(
                "  • [{}] {:?} {} {} Lot ({} lbr) @ {:.2} {} (Fee={:.2}, Realized PnL={:+.2} {})\n",
                f.order_id,
                f.side,
                f.symbol,
                f.lots,
                f.shares,
                f.price_per_share,
                f.currency,
                f.broker_fee,
                f.realized_pnl,
                f.currency
            ));
        }
    }

    out
}

/// Local & hybrid stock broker adapter supporting `PaperIdx` simulation as well as `Alpaca`, `Ibkr`, and `IdxWebhook`.
pub struct StockBrokerAdapter<S, C> {
    http: reqwest::Client,
    bot_cfg: BotConfig,
    api_key: Option<String>,
    api_secret: Option<String>,
    state_store: S,
    clock: C,
}

impl<S: StateStorePort, C: ClockPort> StockBrokerAdapter<S, C> {
    /// Creates a new [`StockBrokerAdapter`] reading optional broker credentials from environment variables.
    pub fn from_env(bot_cfg: &BotConfig, state_store: S, clock: C) -> Self {
        let api_key = std::env::var(&bot_cfg.stock_broker.api_key_env)
            .ok()
            .filter(|s| !s.trim().is_empty());
        let api_secret = std::env::var(&bot_cfg.stock_broker.api_secret_env)
            .ok()
            .filter(|s| !s.trim().is_empty());
        Self::new(bot_cfg.clone(), api_key, api_secret, state_store, clock)
    }

    /// Creates a new [`StockBrokerAdapter`] with explicit optional credentials.
    pub fn new(
        bot_cfg: BotConfig,
        api_key: Option<String>,
        api_secret: Option<String>,
        state_store: S,
        clock: C,
    ) -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        Self {
            http,
            bot_cfg,
            api_key,
            api_secret,
            state_store,
            clock,
        }
    }

    async fn dispatch_external_broker_order(
        &self,
        req: &StockOrderRequest,
        sizing: &IdxLotSizing,
    ) -> Result<Option<String>, DomainError> {
        let provider = self.bot_cfg.stock_broker.provider;
        if provider == StockBrokerProvider::PaperIdx {
            return Ok(None);
        }

        let key = self.api_key.as_deref().ok_or_else(|| DomainError::ExchangeError {
            message: format!(
                "Broker saham '{}' membutuhkan environment variable {}",
                provider, self.bot_cfg.stock_broker.api_key_env
            ),
        })?;

        let (path, payload) = build_external_broker_order_payload(provider, req, sizing);
        let url = format!(
            "{}{}",
            self.bot_cfg.stock_broker.api_base_url.trim_end_matches('/'),
            path
        );

        let mut builder = self.http.post(&url).json(&payload);
        match provider {
            StockBrokerProvider::Alpaca => {
                builder = builder.header("APCA-API-KEY-ID", key);
                if let Some(sec) = &self.api_secret {
                    builder = builder.header("APCA-API-SECRET-KEY", sec);
                }
            }
            StockBrokerProvider::Ibkr | StockBrokerProvider::IdxWebhook => {
                builder = builder.bearer_auth(key).header("X-API-Key", key);
            }
            StockBrokerProvider::PaperIdx => {}
        }

        let resp = builder.send().await.map_err(|e| DomainError::ExchangeError {
            message: format!("Stock broker HTTP order request failed: {}", e),
        })?;
        if !resp.status().is_success() {
            return Err(DomainError::ExchangeError {
                message: format!("Stock broker returned HTTP {}", resp.status()),
            });
        }
        let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
        let remote_id = body["id"]
            .as_str()
            .or_else(|| body["order_id"].as_str())
            .map(|s| s.to_string());
        Ok(remote_id)
    }
}

#[async_trait]
impl<S: StateStorePort, C: ClockPort> StockBrokerPort for StockBrokerAdapter<S, C> {
    async fn place_stock_order(&self, req: &StockOrderRequest) -> Result<StockOrderFill, DomainError> {
        let sizing = calculate_idx_lot_sizing(
            &req.symbol,
            req.lots,
            req.price_per_share,
            req.side,
            &self.bot_cfg.stock_broker,
        )?;

        let remote_order_id = self.dispatch_external_broker_order(req, &sizing).await?;
        let now_ms = self.clock.now_ms();

        // Inquiry outside mutation: load current state
        let mut state = self
            .state_store
            .load_state()?
            .unwrap_or_else(|| BotState::new(&self.bot_cfg));

        let portfolio = &mut state.stock_portfolio;
        let mut realized_pnl = 0.0;

        match req.side {
            OrderSide::Buy => {
                match sizing.market {
                    StockMarketKind::Idx => {
                        if portfolio.cash_idr < sizing.total_cost_with_fee {
                            return Err(DomainError::RiskLimitExceeded {
                                reason: format!(
                                    "Saldo Kas IDR (Rp {:.0}) tidak cukup untuk membeli {} ({} Lot = Rp {:.0} termasuk fee 0.15%)",
                                    portfolio.cash_idr,
                                    sizing.symbol,
                                    sizing.lots,
                                    sizing.total_cost_with_fee
                                ),
                            });
                        }
                        portfolio.cash_idr -= sizing.total_cost_with_fee;
                    }
                    StockMarketKind::UsGlobal => {
                        if portfolio.cash_usd < sizing.total_cost_with_fee {
                            return Err(DomainError::RiskLimitExceeded {
                                reason: format!(
                                    "Saldo Kas USD (${:.2}) tidak cukup untuk membeli {} ({} shares = ${:.2})",
                                    portfolio.cash_usd,
                                    sizing.symbol,
                                    sizing.shares,
                                    sizing.total_cost_with_fee
                                ),
                            });
                        }
                        portfolio.cash_usd -= sizing.total_cost_with_fee;
                    }
                }

                if let Some(pos) = portfolio
                    .positions
                    .iter_mut()
                    .find(|p| p.symbol == sizing.symbol)
                {
                    let prev_cost = (pos.shares as f64) * pos.avg_entry_price;
                    let new_shares = pos.shares + sizing.shares;
                    pos.avg_entry_price = (prev_cost + sizing.gross_amount) / (new_shares as f64);
                    pos.lots += sizing.lots;
                    pos.shares = new_shares;
                    pos.last_price = sizing.price_per_share;
                    pos.unrealized_pnl =
                        (pos.last_price - pos.avg_entry_price) * (pos.shares as f64);
                    if req.stop_loss.is_some() {
                        pos.stop_loss = req.stop_loss;
                    }
                    if req.take_profit.is_some() {
                        pos.take_profit = req.take_profit;
                    }
                } else {
                    portfolio.positions.push(StockPosition {
                        symbol: sizing.symbol.clone(),
                        market: sizing.market,
                        currency: sizing.currency.clone(),
                        lots: sizing.lots,
                        shares: sizing.shares,
                        avg_entry_price: sizing.price_per_share,
                        last_price: sizing.price_per_share,
                        unrealized_pnl: 0.0,
                        stop_loss: req.stop_loss,
                        take_profit: req.take_profit,
                    });
                }
            }
            OrderSide::Sell => {
                let idx_opt = portfolio
                    .positions
                    .iter()
                    .position(|p| p.symbol == sizing.symbol);
                let Some(idx) = idx_opt else {
                    return Err(DomainError::ExchangeError {
                        message: format!(
                            "Tidak ada kepemilikan saham '{}' di portofolio untuk dijual",
                            sizing.symbol
                        ),
                    });
                };

                let sell_lots = sizing.lots.min(portfolio.positions[idx].lots);
                let sell_sizing = calculate_idx_lot_sizing(
                    &sizing.symbol,
                    sell_lots,
                    req.price_per_share,
                    OrderSide::Sell,
                    &self.bot_cfg.stock_broker,
                )?;
                let avg_entry = portfolio.positions[idx].avg_entry_price;
                let cost_basis = (sell_sizing.shares as f64) * avg_entry;
                realized_pnl = sell_sizing.total_cost_with_fee - cost_basis;

                match sell_sizing.market {
                    StockMarketKind::Idx => {
                        portfolio.cash_idr += sell_sizing.total_cost_with_fee;
                        portfolio.realized_pnl_idr += realized_pnl;
                    }
                    StockMarketKind::UsGlobal => {
                        portfolio.cash_usd += sell_sizing.total_cost_with_fee;
                        portfolio.realized_pnl_usd += realized_pnl;
                    }
                }

                if sell_lots >= portfolio.positions[idx].lots {
                    portfolio.positions.remove(idx);
                } else {
                    let pos = &mut portfolio.positions[idx];
                    pos.lots -= sell_lots;
                    pos.shares -= sell_sizing.shares;
                    pos.last_price = req.price_per_share;
                    pos.unrealized_pnl =
                        (pos.last_price - pos.avg_entry_price) * (pos.shares as f64);
                }
            }
        }

        let fill = StockOrderFill {
            order_id: remote_order_id.unwrap_or_else(|| format!("STK-{}", now_ms)),
            broker: self.bot_cfg.stock_broker.provider,
            symbol: sizing.symbol,
            market: sizing.market,
            currency: sizing.currency,
            side: req.side,
            lots: sizing.lots,
            shares: sizing.shares,
            price_per_share: sizing.price_per_share,
            gross_amount: sizing.gross_amount,
            broker_fee: sizing.broker_fee,
            net_amount: sizing.total_cost_with_fee,
            realized_pnl,
            timestamp_ms: now_ms,
        };

        portfolio.recent_fills.push(fill.clone());
        if portfolio.recent_fills.len() > 50 {
            let excess = portfolio.recent_fills.len() - 50;
            portfolio.recent_fills.drain(0..excess);
        }

        self.state_store.save_state(&state)?;
        Ok(fill)
    }

    async fn fetch_stock_portfolio(&self) -> Result<StockPortfolioSnapshot, DomainError> {
        let state = self
            .state_store
            .load_state()?
            .unwrap_or_else(|| BotState::new(&self.bot_cfg));
        Ok(state.stock_portfolio)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeClock(i64);
    impl ClockPort for FakeClock {
        fn now_ms(&self) -> i64 {
            self.0
        }
    }

    #[derive(Default)]
    struct FakeStore {
        state: Mutex<Option<BotState>>,
    }
    impl StateStorePort for FakeStore {
        fn load_state(&self) -> Result<Option<BotState>, DomainError> {
            Ok(self.state.lock().unwrap().clone())
        }
        fn save_state(&self, state: &BotState) -> Result<(), DomainError> {
            *self.state.lock().unwrap() = Some(state.clone());
            Ok(())
        }
    }

    #[tokio::test]
    async fn should_buy_average_up_and_sell_idx_stock_with_indonesian_lot_and_fees() {
        let cfg = BotConfig::default();
        let store = FakeStore::default();
        let broker = StockBrokerAdapter::new(cfg.clone(), None, None, store, FakeClock(1_700_000_000_000));

        // 1. Buy 10 Lots of BBCA.JK @ Rp 9,900 (1,000 shares = Rp 9,900,000 + 0.15% fee Rp 14,850 = Rp 9,914,850)
        let buy1 = broker
            .place_stock_order(&StockOrderRequest {
                symbol: "BBCA.JK".to_string(),
                side: OrderSide::Buy,
                lots: 10,
                price_per_share: 9_900.0,
                stop_loss: Some(9_600.0),
                take_profit: Some(10_500.0),
            })
            .await
            .unwrap();
        assert_eq!(buy1.shares, 1_000);
        assert!((buy1.broker_fee - 14_850.0).abs() < 1e-6);

        // 2. Average up: Buy another 10 Lots @ Rp 10,100 -> new avg_entry_price = Rp 10,000 (20 Lots / 2,000 shares)
        let _buy2 = broker
            .place_stock_order(&StockOrderRequest {
                symbol: "BBCA.JK".to_string(),
                side: OrderSide::Buy,
                lots: 10,
                price_per_share: 10_100.0,
                stop_loss: None,
                take_profit: None,
            })
            .await
            .unwrap();

        let snap = broker.fetch_stock_portfolio().await.unwrap();
        assert_eq!(snap.positions.len(), 1);
        assert_eq!(snap.positions[0].lots, 20);
        assert!((snap.positions[0].avg_entry_price - 10_000.0).abs() < 1e-6);

        // 3. Sell 20 Lots @ Rp 10,500 -> gross Rp 21,000,000 - 0.25% sell fee (Rp 52,500) = Rp 20,947,500
        // Cost basis = Rp 20,000,000 -> realized PnL = +Rp 947,500
        let sell = broker
            .place_stock_order(&StockOrderRequest {
                symbol: "BBCA.JK".to_string(),
                side: OrderSide::Sell,
                lots: 20,
                price_per_share: 10_500.0,
                stop_loss: None,
                take_profit: None,
            })
            .await
            .unwrap();
        assert!((sell.realized_pnl - 947_500.0).abs() < 1e-6);

        let snap_after = broker.fetch_stock_portfolio().await.unwrap();
        assert!(snap_after.positions.is_empty());
        assert!((snap_after.realized_pnl_idr - 947_500.0).abs() < 1e-6);

        let report = format_stock_portfolio_report(&cfg.stock_broker, &snap_after);
        assert!(report.contains("BBCA.JK"));
        assert!(report.contains("paper_idx"));
    }

    #[test]
    fn should_build_external_broker_order_payloads_for_alpaca_ibkr_and_idx_webhook() {
        let cfg = StockBrokerConfig::default();
        let req = StockOrderRequest {
            symbol: "NVDA".to_string(),
            side: OrderSide::Buy,
            lots: 5,
            price_per_share: 140.0,
            stop_loss: Some(132.0),
            take_profit: Some(158.0),
        };
        let sizing =
            calculate_idx_lot_sizing("NVDA", 5, 140.0, OrderSide::Buy, &cfg).unwrap();

        let (alpaca_path, alpaca_json) =
            build_external_broker_order_payload(StockBrokerProvider::Alpaca, &req, &sizing);
        assert_eq!(alpaca_path, "/v2/orders");
        assert_eq!(alpaca_json["symbol"], "NVDA");
        assert_eq!(alpaca_json["qty"], "5");

        let (ibkr_path, ibkr_json) =
            build_external_broker_order_payload(StockBrokerProvider::Ibkr, &req, &sizing);
        assert_eq!(ibkr_path, "/v1/api/iserver/account/orders");
        assert_eq!(ibkr_json["orders"][0]["ticker"], "NVDA");

        let idx_sizing =
            calculate_idx_lot_sizing("BBCA.JK", 10, 9_950.0, OrderSide::Buy, &cfg).unwrap();
        let (idx_path, idx_json) =
            build_external_broker_order_payload(StockBrokerProvider::IdxWebhook, &req, &idx_sizing);
        assert_eq!(idx_path, "/api/v1/idx/orders");
        assert_eq!(idx_json["market"], "BEI_IDX");
        assert_eq!(idx_json["lots"], 10);
        assert_eq!(idx_json["shares"], 1_000);
    }
}
