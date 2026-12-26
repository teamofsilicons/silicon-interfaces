//! Acknowledge upstream secret receipts only after the local encrypted receipt is durable.
//! Failed acknowledgements remain pending and are retried across process restarts.
//! Saving a receipt wakes this work. Once a minute it looks for what another server left behind.
use super::*;
use std::time::Duration;

/// The next look when something is left to do, and when nothing is.
const SOON: Duration = Duration::from_secs(5);
const LATER: Duration = Duration::from_secs(60);

pub async fn run(app: App) {
    let mut pause = SOON;
    loop {
        let woken = async {
            tokio::select! {
                () = app.receipt_saved.notified() => {}
                () = tokio::time::sleep(pause) => {}
            }
        };
        if !app.health.round(&app.db, woken).await {
            return;
        }
        pause = match acknowledge(&app).await {
            Ok(done) if done < MOST => LATER,
            Ok(_) => SOON,
            Err(e) => {
                tracing::warn!(code=%e.code,"Accounts receipt acknowledgement will retry");
                SOON
            }
        };
    }
}
/// How many receipts one look takes on.
const MOST: usize = 20;

/// Returns how many receipts it acknowledged. A server claims one receipt for a minute, longer than
/// Accounts may take to answer, so that every receipt is sent by one server and none waits for
/// another. No transaction is open while Accounts is asked.
pub(crate) async fn acknowledge(app: &App) -> Result<usize> {
    for done in 0..MOST {
        let claimed: Option<(Uuid, String)> = sqlx::query_as(
            "UPDATE operations SET ack_claimed_until=now()+interval '1 minute' WHERE id=(
              SELECT id FROM operations
              WHERE response_cipher IS NOT NULL AND NOT accounts_acknowledged AND (ack_claimed_until IS NULL OR ack_claimed_until<now())
              ORDER BY ack_claimed_until NULLS FIRST,created_at LIMIT 1 FOR UPDATE SKIP LOCKED
            ) RETURNING id,target_id",
        )
        .fetch_optional(&app.db)
        .await?;
        let Some((id, interface_id)) = claimed else {
            return Ok(done);
        };
        let sent = internal(
            app,
            reqwest::Method::POST,
            "/sync/ack",
            Some(&json!({"interface_id":interface_id,"key":id.to_string()})),
            None,
        )
        .await;
        let result = match &sent {
            Ok(_) => "UPDATE operations SET accounts_acknowledged=true WHERE id=$1",
            Err(_) => {
                "UPDATE operations SET ack_claimed_until=now()+interval '4 seconds' WHERE id=$1"
            }
        };
        sqlx::query(result).bind(id).execute(&app.db).await?;
        sent?;
    }
    Ok(MOST)
}
