use sqlx::PgPool;

use super::{Begun, Job, StartedBy, held};

const RUN_ASKED_FOR_BEGAN: &str =
    "UPDATE scheduled_job SET run_asked_by_change = NULL WHERE job_name = $1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admitted {
    Began(StartedBy),
    GoesOn,
    Paused,
    Rests,
}

impl Admitted {
    pub fn has_an_open_run(self) -> bool {
        matches!(self, Self::Began(_) | Self::GoesOn)
    }
}

pub async fn admit<J: Job>(pool: &PgPool, job: &J) -> Result<Admitted, sqlx::Error> {
    let definition = job.definition();
    let mut transaction = pool.begin().await?;
    let held = held(&mut transaction, definition.name).await?;
    let standing = job.standing(&mut transaction).await?;
    let admitted = match (standing.open, held.paused_by) {
        (true, Some(pause)) => {
            job.ask_to_stop(&mut transaction, pause).await?;
            Admitted::GoesOn
        }
        (true, None) => Admitted::GoesOn,
        (false, Some(_)) => Admitted::Paused,
        (false, None) => {
            let due = standing
                .started_last
                .is_none_or(|last| last < definition.schedule.slot_of(held.at));
            let by = match held.run_asked_by_change {
                Some(change) => Some(StartedBy::Staff { change }),
                None if due => Some(StartedBy::Timer),
                None => None,
            };
            match by {
                None => Admitted::Rests,
                Some(by) => {
                    let begun = Begun { by, at: held.at };
                    if !job.begin(&mut transaction, begun).await? {
                        Admitted::GoesOn
                    } else {
                        if by.change().is_some() {
                            sqlx::query(RUN_ASKED_FOR_BEGAN)
                                .bind(definition.name)
                                .execute(&mut *transaction)
                                .await?;
                        }
                        Admitted::Began(by)
                    }
                }
            }
        }
    };
    transaction.commit().await?;
    Ok(admitted)
}
