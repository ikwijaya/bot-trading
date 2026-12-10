use crate::core::domain::{
    AiAssessment, CommitteeOpinion, CommitteeRole, CommitteeVerdict, Position, SignalAction,
    TechnicalSignal,
};

/// Minimum Risk Reviewer confidence on `Hold`/`Close` required to veto a directional trade.
pub const RISK_VETO_CONFIDENCE_THRESHOLD: f64 = 0.65;

/// Minimum net directional margin between Bull and Bear scores to avoid a `Hold` tie.
pub const COMMITTEE_DIRECTION_MARGIN: f64 = 0.10;

/// Builds `(system_prompt, user_prompt)` for a single committee role (`Bull`, `Bear`, or `Risk`).
///
/// Pure function with no I/O: callers pass market data and optional context strings, then send
/// the returned prompts through any LLM adapter.
pub fn build_committee_role_prompt(
    role: CommitteeRole,
    symbol: &str,
    signal: &TechnicalSignal,
    open_positions: &[Position],
    learned_skills: Option<&str>,
    market_intel: Option<&str>,
) -> (String, String) {
    let system_prompt = match role {
        CommitteeRole::Bull => {
            "You are the BULL Analyst in a quantitative trading committee. \
             Build the strongest evidence-based case for a LONG entry (or HOLD if no bullish edge). \
             Respond ONLY with valid JSON: {\"action\":\"long|short|hold|close\",\"confidence\":0.0-1.0,\"reasoning\":\"concise bull case\"}."
        }
        CommitteeRole::Bear => {
            "You are the BEAR Analyst in a quantitative trading committee. \
             Build the strongest evidence-based case for a SHORT entry or downside risk (or HOLD if no bearish edge). \
             Respond ONLY with valid JSON: {\"action\":\"long|short|hold|close\",\"confidence\":0.0-1.0,\"reasoning\":\"concise bear case\"}."
        }
        CommitteeRole::Risk => {
            "You are the RISK Reviewer in a quantitative trading committee. \
             Audit volatility (ATR), RSI extremes, and open position exposure. \
             Return \"hold\" with confidence >= 0.65 to VETO unsafe trades, or align with the safer direction. \
             Respond ONLY with valid JSON: {\"action\":\"long|short|hold|close\",\"confidence\":0.0-1.0,\"reasoning\":\"concise risk review\"}."
        }
    }
    .to_string();

    let pos_text = if open_positions.is_empty() {
        "none".to_string()
    } else {
        open_positions
            .iter()
            .map(|p| {
                format!(
                    "{:?} qty={:.3} entry={:.2} uPnL={:+.2}",
                    p.side, p.quantity, p.entry_price, p.unrealized_pnl
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
    };

    let mut user_prompt = format!(
        "Symbol: {symbol}\nPrice: {:.2} | FastEMA: {:.2} | SlowEMA: {:.2} | RSI: {:.2} | ATR: {:.2}\n\
         Technical Signal: {:?} (conf={:.2}) — {}\nOpen Positions: {pos_text}",
        signal.last_price,
        signal.fast_ema,
        signal.slow_ema,
        signal.rsi,
        signal.atr,
        signal.action,
        signal.confidence,
        signal.reason
    );

    if let Some(skills) = learned_skills.map(str::trim).filter(|s| !s.is_empty()) {
        user_prompt.push_str(&format!("\nLearned Rules:\n{skills}"));
    }
    if let Some(intel) = market_intel.map(str::trim).filter(|s| !s.is_empty()) {
        user_prompt.push_str(&format!("\nMarket Intel:\n{intel}"));
    }

    (system_prompt, user_prompt)
}

/// Synthesizes Bull, Bear, and Risk committee opinions into one deterministic [`CommitteeVerdict`].
///
/// Flow:
/// 1. Check Risk Reviewer veto (`Hold`/`Close` with confidence >= [`RISK_VETO_CONFIDENCE_THRESHOLD`]).
/// 2. Compute net directional scores from Bull and Bear opinions (clamped to `0.0..=1.0`).
/// 3. Require margin >= [`COMMITTEE_DIRECTION_MARGIN`] to pick `Long` or `Short`; otherwise `Hold`.
/// 4. Format a concise `[Committee]` summary combining all available role reasons.
pub fn synthesize_committee_verdict(
    bull: Option<&CommitteeOpinion>,
    bear: Option<&CommitteeOpinion>,
    risk: Option<&CommitteeOpinion>,
) -> CommitteeVerdict {
    let summary = format_committee_summary(bull, bear, risk);

    // 1. Risk Reviewer veto check
    if let Some(r) = risk {
        let r_conf = clamp_conf(r.confidence);
        if matches!(r.action, SignalAction::Hold | SignalAction::Close)
            && r_conf >= RISK_VETO_CONFIDENCE_THRESHOLD
        {
            return CommitteeVerdict {
                action: r.action,
                confidence: r_conf,
                vetoed_by_risk: true,
                summary: format!("[Risk Veto] {summary}"),
            };
        }
    }

    // 2. Directional scoring from Bull & Bear
    let bull_score = bull.map_or(0.0, |o| match o.action {
        SignalAction::Long => clamp_conf(o.confidence),
        _ => 0.0,
    });
    let bear_score = bear.map_or(0.0, |o| match o.action {
        SignalAction::Short => clamp_conf(o.confidence),
        _ => 0.0,
    });

    let diff = bull_score - bear_score;
    let (action, base_conf) = if diff >= COMMITTEE_DIRECTION_MARGIN {
        (SignalAction::Long, bull_score)
    } else if -diff >= COMMITTEE_DIRECTION_MARGIN {
        (SignalAction::Short, bear_score)
    } else {
        let hold_conf = risk.map_or(0.5, |r| clamp_conf(r.confidence));
        return CommitteeVerdict {
            action: SignalAction::Hold,
            confidence: hold_conf,
            vetoed_by_risk: false,
            summary,
        };
    };

    // 3. Adjust confidence slightly when Risk aligns with the winning direction
    let final_conf = match risk {
        Some(r) if r.action == action => clamp_conf((base_conf + clamp_conf(r.confidence)) / 2.0),
        Some(r) if r.action == SignalAction::Hold => clamp_conf(base_conf * (1.0 - clamp_conf(r.confidence) * 0.3)),
        _ => clamp_conf(base_conf),
    };

    CommitteeVerdict {
        action,
        confidence: final_conf,
        vetoed_by_risk: false,
        summary,
    }
}

impl CommitteeVerdict {
    /// Converts this verdict into the standard [`AiAssessment`] consumed by the trading agent.
    pub fn into_assessment(self) -> AiAssessment {
        AiAssessment {
            action: self.action,
            confidence: self.confidence,
            reasoning: self.summary,
        }
    }
}

fn clamp_conf(v: f64) -> f64 {
    if v.is_nan() {
        0.0
    } else {
        v.clamp(0.0, 1.0)
    }
}

fn format_committee_summary(
    bull: Option<&CommitteeOpinion>,
    bear: Option<&CommitteeOpinion>,
    risk: Option<&CommitteeOpinion>,
) -> String {
    let part = |label: &str, op: Option<&CommitteeOpinion>| -> String {
        match op {
            Some(o) => format!(
                "{label}:{:?}({:.0}%) {}",
                o.action,
                clamp_conf(o.confidence) * 100.0,
                o.reasoning.trim()
            ),
            None => format!("{label}:unavailable"),
        }
    };
    format!(
        "{} | {} | {}",
        part("Bull", bull),
        part("Bear", bear),
        part("Risk", risk)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opinion(role: CommitteeRole, action: SignalAction, confidence: f64, reason: &str) -> CommitteeOpinion {
        CommitteeOpinion {
            role,
            action,
            confidence,
            reasoning: reason.to_string(),
        }
    }

    fn sample_signal() -> TechnicalSignal {
        TechnicalSignal {
            action: SignalAction::Long,
            fast_ema: 65_200.0,
            slow_ema: 64_900.0,
            rsi: 57.5,
            atr: 210.0,
            last_price: 65_300.0,
            confidence: 0.72,
            reason: "EMA bullish crossover".to_string(),
        }
    }

    #[test]
    fn should_select_long_when_bull_dominates_and_risk_approves() {
        let bull = opinion(CommitteeRole::Bull, SignalAction::Long, 0.85, "Strong breakout");
        let bear = opinion(CommitteeRole::Bear, SignalAction::Short, 0.30, "Minor resistance");
        let risk = opinion(CommitteeRole::Risk, SignalAction::Long, 0.75, "ATR manageable");

        let verdict = synthesize_committee_verdict(Some(&bull), Some(&bear), Some(&risk));
        assert_eq!(verdict.action, SignalAction::Long);
        assert!(!verdict.vetoed_by_risk);
        assert!((verdict.confidence - 0.80).abs() < 1e-6);
        assert!(verdict.summary.contains("Bull:Long"));
        assert!(verdict.summary.contains("Bear:Short"));
        assert!(verdict.summary.contains("Risk:Long"));

        let assessment = verdict.into_assessment();
        assert_eq!(assessment.action, SignalAction::Long);
    }

    #[test]
    fn should_select_short_when_bear_dominates_and_risk_approves() {
        let bull = opinion(CommitteeRole::Bull, SignalAction::Hold, 0.40, "Weak momentum");
        let bear = opinion(CommitteeRole::Bear, SignalAction::Short, 0.82, "Breakdown below support");
        let risk = opinion(CommitteeRole::Risk, SignalAction::Short, 0.70, "Controlled risk");

        let verdict = synthesize_committee_verdict(Some(&bull), Some(&bear), Some(&risk));
        assert_eq!(verdict.action, SignalAction::Short);
        assert!(!verdict.vetoed_by_risk);
        assert!((verdict.confidence - 0.76).abs() < 1e-6);
    }

    #[test]
    fn should_veto_directional_trade_when_risk_reviewer_flags_high_risk() {
        let bull = opinion(CommitteeRole::Bull, SignalAction::Long, 0.90, "Parabolic rally");
        let bear = opinion(CommitteeRole::Bear, SignalAction::Hold, 0.20, "No short setup");
        let risk = opinion(CommitteeRole::Risk, SignalAction::Hold, 0.80, "RSI overbought & high ATR");

        let verdict = synthesize_committee_verdict(Some(&bull), Some(&bear), Some(&risk));
        assert_eq!(verdict.action, SignalAction::Hold);
        assert!(verdict.vetoed_by_risk);
        assert!(verdict.summary.starts_with("[Risk Veto]"));
    }

    #[test]
    fn should_return_hold_when_bull_and_bear_are_tied() {
        let bull = opinion(CommitteeRole::Bull, SignalAction::Long, 0.70, "EMA up");
        let bear = opinion(CommitteeRole::Bear, SignalAction::Short, 0.65, "Resistance overhead");
        let risk = opinion(CommitteeRole::Risk, SignalAction::Hold, 0.40, "Neutral");

        let verdict = synthesize_committee_verdict(Some(&bull), Some(&bear), Some(&risk));
        assert_eq!(verdict.action, SignalAction::Hold);
        assert!(!verdict.vetoed_by_risk);
    }

    #[test]
    fn should_handle_partial_and_total_role_failures_safely() {
        let bull = opinion(CommitteeRole::Bull, SignalAction::Long, 1.5, "Clamped bull");
        let verdict = synthesize_committee_verdict(Some(&bull), None, None);
        assert_eq!(verdict.action, SignalAction::Long);
        assert!((verdict.confidence - 1.0).abs() < 1e-6);
        assert!(verdict.summary.contains("Bear:unavailable"));

        let all_none = synthesize_committee_verdict(None, None, None);
        assert_eq!(all_none.action, SignalAction::Hold);
        assert!(!all_none.vetoed_by_risk);
    }

    #[test]
    fn should_build_distinct_prompts_for_each_committee_role() {
        let sig = sample_signal();
        let (sys_bull, usr_bull) = build_committee_role_prompt(
            CommitteeRole::Bull,
            "BTCUSDT",
            &sig,
            &[],
            Some("Avoid RSI > 75"),
            Some("ETF inflows positive"),
        );
        let (sys_bear, _) =
            build_committee_role_prompt(CommitteeRole::Bear, "BTCUSDT", &sig, &[], None, None);
        let (sys_risk, _) =
            build_committee_role_prompt(CommitteeRole::Risk, "BTCUSDT", &sig, &[], None, None);

        assert!(sys_bull.contains("BULL Analyst"));
        assert!(sys_bear.contains("BEAR Analyst"));
        assert!(sys_risk.contains("RISK Reviewer"));
        assert!(usr_bull.contains("BTCUSDT"));
        assert!(usr_bull.contains("Avoid RSI > 75"));
        assert!(usr_bull.contains("ETF inflows positive"));
    }
}
