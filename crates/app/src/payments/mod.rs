pub mod confirm;
pub mod fake;
pub mod gateway;
pub mod refund;
pub mod toss;

use std::sync::Arc;

use sqlx::PgPool;

use crate::config::PaymentSetup;
use gateway::PaymentGateway;

pub fn build_gateway(setup: &PaymentSetup, pool: &PgPool) -> Arc<dyn PaymentGateway> {
    match setup {
        PaymentSetup::Fake { webhook_secret } => {
            Arc::new(fake::FakeGateway::new(pool.clone(), webhook_secret.clone()))
        }
        PaymentSetup::Toss(settings) => Arc::new(toss::TossGateway::new(settings)),
    }
}
