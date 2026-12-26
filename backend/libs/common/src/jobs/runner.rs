use std::time::Duration;

use sqlx::PgPool;
use tokio::time::sleep;
use tracing::warn;

use super::{Admitted, Job, admit};

pub async fn look<J: Job>(pool: &PgPool, job: &J) -> Result<Admitted, sqlx::Error> {
    let admitted = admit(pool, job).await?;
    if admitted.has_an_open_run() {
        job.turn().await?;
    }
    Ok(admitted)
}

pub async fn look_every<J: Job>(pool: PgPool, job: J, every: Duration) {
    loop {
        if let Err(failure) = look(&pool, &job).await {
            warn!(job = job.definition().name, error = %failure, "Could not go on with a scheduled job");
        }
        sleep(every).await;
    }
}
