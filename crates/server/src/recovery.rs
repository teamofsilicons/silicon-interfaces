//! Acknowledge upstream secret receipts only after the local encrypted receipt is durable.
//! Failed acknowledgements remain pending and are retried across process restarts.
use super::*;
pub async fn run(app: App) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        interval.tick().await;
        if let Err(e) = acknowledge(&app).await {
            tracing::warn!(code=%e.code,"Accounts receipt acknowledgement will retry");
        }
    }
}
async fn acknowledge(app: &App) -> Result<()> {
    let rows=sqlx::query("SELECT id,target_id FROM operations WHERE response_cipher IS NOT NULL AND NOT accounts_acknowledged ORDER BY created_at LIMIT 20").fetch_all(&app.db).await?;
    for row in rows {
        let id: Uuid = row.get("id");
        let interface_id: String = row.get("target_id");
        internal(
            app,
            reqwest::Method::POST,
            "/sync/ack",
            Some(&json!({"interface_id":interface_id,"key":id.to_string()})),
            None,
        )
        .await?;
        sqlx::query("UPDATE operations SET accounts_acknowledged=true WHERE id=$1 AND response_cipher IS NOT NULL").bind(id).execute(&app.db).await?;
    }
    Ok(())
}
