use std::{collections::BTreeMap, error::Error, fmt, time::Duration};

use jaypay_common::database::Database;
use sqlx::{Connection, FromRow, PgConnection, PgPool, migrate::MigrateError};
use tokio::time::sleep;
use tracing::{error, info, warn};

use crate::adapter::persistence::{applied, held_for_migrations, migrations, released};

pub const DATABASE: &str = "money";
pub const OWNER: &str = "money_owner";
pub const LAST_MIGRATION_OF_AN_ADMINISTRATOR: i64 = 20;
pub const OWNERSHIP_ATTEMPTS: u32 = 60;
const OWNERSHIP_PAUSE: Duration = Duration::from_secs(1);
const LOCK_NOT_AVAILABLE: &str = "55P03";

const WHERE_AND_WHO: &str = "SELECT current_database()::text, current_user::text";
const OWNER_EXISTS: &str = "SELECT EXISTS (SELECT FROM pg_roles WHERE rolname = 'money_owner')";
const BECOME_THE_OWNER: &str = "SET ROLE money_owner";
const HISTORY_EXISTS: &str = "SELECT to_regclass('public._sqlx_migrations') IS NOT NULL";
const MIGRATION_DONE: &str =
    "SELECT EXISTS (SELECT FROM public._sqlx_migrations WHERE version = $1 AND success)";
const WAIT_FOR_A_LOCK_AT_MOST: &str = "SET lock_timeout = '5s'";
const OWNER_MAY_CREATE_ROLES: &str =
    "SELECT rolcreaterole FROM pg_roles WHERE rolname = 'money_owner'";
const DATABASE_OWNED_BY_ANOTHER: &str = "SELECT datdba <> 'money_owner'::regrole \
     FROM pg_database WHERE datname = current_database()";
const DATABASE_GIVEN: &str = "ALTER DATABASE money OWNER TO money_owner";
const MAY_NOT_ACT_AS_THE_OWNER: &str = "SELECT NOT (pg_has_role(current_user, 'money_owner', 'USAGE') \
     AND pg_has_role(current_user, 'money_owner', 'SET'))";
const OWNER_LENT: &str = "GRANT money_owner TO CURRENT_USER WITH INHERIT TRUE, SET TRUE";
const NEEDS_CONNECT_OF_ITS_OWN: &str = "SELECT NOT r.rolsuper AND d.datdba = 'money_owner'::regrole \
     FROM pg_roles r, pg_database d WHERE r.rolname = current_user AND d.datname = current_database()";
const MAY_CONNECT_WITHOUT_THE_OWNER: &str = "GRANT CONNECT ON DATABASE money TO CURRENT_USER";
const OWNER_LENT_TO_ITSELF: &str = "SELECT EXISTS (SELECT FROM pg_auth_members m \
     JOIN pg_roles r ON r.oid = m.roleid \
     WHERE r.rolname = 'money_owner' AND m.member = current_user::regrole AND m.grantor = m.member)";
const NOT_YET_PROVISIONED: &str = "\
SELECT CASE WHEN bool_or(a.privilege_type = 'CONNECT') THEN 'PUBLIC may connect'
            ELSE 'PUBLIC may create temporary tables' END
FROM pg_database d CROSS JOIN LATERAL aclexplode(COALESCE(d.datacl, acldefault('d', d.datdba))) a
WHERE d.datname = current_database() AND a.grantee = 0 AND a.privilege_type IN ('CONNECT', 'TEMPORARY')
HAVING count(*) > 0
UNION ALL
SELECT format('%s may not connect', account) FROM unnest(ARRAY['clickhouse_money', 'money_migrator', 'money_service']) AS account
WHERE CASE WHEN EXISTS (SELECT FROM pg_roles WHERE rolname = account)
  THEN NOT has_database_privilege(account, current_database(), 'CONNECT') ELSE true END";
const OWNER_GIVEN_BACK: &str = "REVOKE money_owner FROM CURRENT_USER";

const OBJECTS_OF_ANOTHER_OWNER: &str = "\
WITH found (kind, name, owner, of_an_extension) AS (
  SELECT CASE c.relkind WHEN 'v' THEN 'VIEW' WHEN 'm' THEN 'MATERIALIZED VIEW'
           WHEN 'S' THEN 'SEQUENCE' WHEN 'f' THEN 'FOREIGN TABLE' ELSE 'TABLE' END,
         c.oid::regclass::text, c.relowner,
         EXISTS (SELECT FROM pg_depend d WHERE d.classid = 'pg_class'::regclass
                   AND d.objid = c.oid AND d.deptype = 'e')
  FROM pg_class c
  WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p', 'v', 'm', 'S', 'f')
    AND NOT (c.relkind = 'S' AND EXISTS (
      SELECT FROM pg_depend d WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid
        AND d.refclassid = 'pg_class'::regclass AND d.deptype IN ('a', 'i')))
  UNION ALL
  SELECT CASE p.prokind WHEN 'p' THEN 'PROCEDURE' WHEN 'a' THEN 'AGGREGATE' ELSE 'FUNCTION' END,
         p.oid::regprocedure::text, p.proowner,
         EXISTS (SELECT FROM pg_depend d WHERE d.classid = 'pg_proc'::regclass
                   AND d.objid = p.oid AND d.deptype = 'e')
  FROM pg_proc p WHERE p.pronamespace = 'public'::regnamespace
  UNION ALL
  SELECT CASE t.typtype WHEN 'd' THEN 'DOMAIN' ELSE 'TYPE' END, t.oid::regtype::text, t.typowner,
         EXISTS (SELECT FROM pg_depend d WHERE d.classid = 'pg_type'::regclass
                   AND d.objid = t.oid AND d.deptype = 'e')
  FROM pg_type t
  WHERE t.typnamespace = 'public'::regnamespace AND t.typtype IN ('e', 'd', 'r', 'c')
    AND (t.typrelid = 0 OR (SELECT c.relkind FROM pg_class c WHERE c.oid = t.typrelid) = 'c')
)
SELECT kind, name, pg_get_userbyid(owner)::text AS owner, of_an_extension,
       owner = current_user::regrole AS ours
FROM found WHERE owner <> 'money_owner'::regrole ORDER BY kind, name";

const WHAT_THE_SERVICE_HOLDS_TOO_MUCH_OF: &str = "\
WITH me AS (SELECT * FROM pg_roles WHERE rolname = current_user)
SELECT why FROM (
  SELECT 'signed in as ' || session_user || ' but acting as ' || current_user AS why
    WHERE session_user <> current_user
  UNION ALL SELECT 'is a superuser' FROM me WHERE rolsuper
  UNION ALL SELECT 'may create databases' FROM me WHERE rolcreatedb
  UNION ALL SELECT 'may create roles' FROM me WHERE rolcreaterole
  UNION ALL SELECT 'may replicate' FROM me WHERE rolreplication
  UNION ALL SELECT 'bypasses row level security' FROM me WHERE rolbypassrls
  UNION ALL SELECT 'owns the database' FROM pg_database, me
    WHERE datname = current_database() AND datdba = me.oid
  UNION ALL SELECT 'owns the schema public' FROM pg_namespace, me
    WHERE nspname = 'public' AND nspowner = me.oid
  UNION ALL SELECT 'owns ' || c.oid::regclass FROM pg_class c, me
    WHERE c.relnamespace = 'public'::regnamespace AND c.relowner = me.oid
  UNION ALL SELECT 'owns ' || p.oid::regprocedure FROM pg_proc p, me
    WHERE p.pronamespace = 'public'::regnamespace AND p.proowner = me.oid
  UNION ALL SELECT 'owns ' || t.oid::regtype FROM pg_type t, me
    WHERE t.typnamespace = 'public'::regnamespace AND t.typowner = me.oid AND t.typrelid = 0
  UNION ALL SELECT 'is a member of ' || r.rolname FROM pg_roles r, me
    WHERE r.oid <> me.oid AND pg_has_role(me.oid, r.oid, 'MEMBER')
  UNION ALL SELECT 'may CREATE in the schema public' FROM me
    WHERE has_schema_privilege(me.oid, 'public', 'CREATE')
  UNION ALL SELECT 'may CREATE in the database' FROM me
    WHERE has_database_privilege(me.oid, current_database(), 'CREATE')
  UNION ALL SELECT format('may %s %s', privilege, journal) FROM me,
    unnest(ARRAY['ledger_entry', 'ledger_line']) journal,
    unnest(ARRAY['UPDATE', 'DELETE', 'TRUNCATE']) privilege
    WHERE to_regclass('public.' || journal) IS NOT NULL
      AND (has_table_privilege(me.oid, to_regclass('public.' || journal), privilege)
        OR (privilege = 'UPDATE'
          AND has_any_column_privilege(me.oid, to_regclass('public.' || journal), privilege)))
) found ORDER BY why";
const HISTORY: &str = "SELECT version, success, checksum FROM public._sqlx_migrations";

#[derive(Debug)]
pub enum SchemaFailed {
    NotTheDatabase(String),
    NoOwnerRole,
    NotTheOwner(String),
    BootstrapFirst,
    BootstrapNotFinished(Vec<String>),
    NotYetProvisioned(Vec<String>),
    OwnedByAnother(Vec<String>),
    OfAnExtension(Vec<String>),
    LeftWithAnotherOwner(Vec<String>),
    OwnerMayCreateRoles,
    HoldsTooMuch(String, Vec<String>),
    NotMigrated(Vec<String>),
    Migration(MigrateError),
    Database(sqlx::Error),
}

impl fmt::Display for SchemaFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotTheDatabase(found) => {
                write!(f, "signed in to the database {found}, not to {DATABASE}")
            }
            Self::NoOwnerRole => write!(
                f,
                "the role {OWNER} does not exist; run postgres/create-databases.sh, the job databases outside the cluster, first"
            ),
            Self::NotTheOwner(found) => {
                write!(f, "SET ROLE {OWNER} left the session as {found}")
            }
            Self::BootstrapFirst => write!(
                f,
                "migration {LAST_MIGRATION_OF_AN_ADMINISTRATOR} is not applied; run money-service bootstrap as the administrator first"
            ),
            Self::BootstrapNotFinished(objects) => write!(
                f,
                "objects of {DATABASE} do not belong to {OWNER} yet; run money-service bootstrap as the administrator again: {}",
                objects.join(", ")
            ),
            Self::NotYetProvisioned(found) => write!(
                f,
                "access to {DATABASE} is not provisioned yet: {}. Follow docs/runbooks/money-migrations.md to rerun postgres/create-databases.sh with the database owner's permissions",
                found.join(", ")
            ),
            Self::OwnedByAnother(objects) => write!(
                f,
                "objects of public belong to a role that is neither the administrator nor {OWNER}: {}",
                objects.join(", ")
            ),
            Self::OfAnExtension(objects) => write!(
                f,
                "objects of public belong to an extension and are left to a person: {}",
                objects.join(", ")
            ),
            Self::LeftWithAnotherOwner(objects) => write!(
                f,
                "objects of public still belong to another role: {}",
                objects.join(", ")
            ),
            Self::OwnerMayCreateRoles => write!(f, "the role {OWNER} has CREATEROLE"),
            Self::HoldsTooMuch(role, why) => write!(
                f,
                "money-service signed in as {role}, which holds more than the service may: {}; sign in as money_service",
                why.join(", ")
            ),
            Self::NotMigrated(why) => write!(
                f,
                "the database {DATABASE} is not at the migrations of this release: {}; run money-service migrate first",
                why.join(", ")
            ),
            Self::Migration(failure) => write!(f, "a migration failed: {failure}"),
            Self::Database(failure) => write!(f, "the database failed: {failure}"),
        }
    }
}

impl Error for SchemaFailed {}

impl From<MigrateError> for SchemaFailed {
    fn from(failure: MigrateError) -> Self {
        Self::Migration(failure)
    }
}

impl From<sqlx::Error> for SchemaFailed {
    fn from(failure: sqlx::Error) -> Self {
        Self::Database(failure)
    }
}

#[derive(FromRow)]
struct Object {
    kind: String,
    name: String,
    owner: String,
    of_an_extension: bool,
    ours: bool,
}

impl Object {
    fn named(&self) -> String {
        format!("{} {} of {}", self.kind, self.name, self.owner)
    }
}

pub async fn bootstrap(database: &Database) -> Result<(), SchemaFailed> {
    let mut alone = database.acquire().await?.detach();
    let done = bootstrap_alone(&mut alone).await;
    let let_go = released(&mut alone).await;
    alone.close().await?;
    done?;
    let_go?;
    Ok(())
}

pub async fn migrate(database: &Database) -> Result<(), SchemaFailed> {
    let mut alone = database.acquire().await?.detach();
    let done = migrate_alone(&mut alone).await;
    let let_go = released(&mut alone).await;
    alone.close().await?;
    done?;
    let_go?;
    Ok(())
}

async fn bootstrap_alone(alone: &mut PgConnection) -> Result<(), SchemaFailed> {
    in_money(alone).await?;
    if !sqlx::query_scalar::<_, bool>(OWNER_EXISTS)
        .fetch_one(&mut *alone)
        .await?
    {
        return Err(SchemaFailed::NoOwnerRole);
    }
    owner_may_not_create_roles(alone).await?;
    held_for_migrations(alone).await?;
    let done = bootstrap_held(alone).await;
    let given_back = owner_given_back(alone).await;
    if let (Err(_), Err(failure)) = (&done, &given_back) {
        error!(
            %failure,
            "The membership of {OWNER} that the bootstrap lent the administrator is not taken back"
        );
    }
    done?;
    given_back?;
    Ok(())
}

async fn bootstrap_held(alone: &mut PgConnection) -> Result<(), SchemaFailed> {
    owner_lent(alone).await?;
    may_connect_without_the_owner(alone).await?;
    if !done(alone, LAST_MIGRATION_OF_AN_ADMINISTRATOR).await? {
        info!(
            through = LAST_MIGRATION_OF_AN_ADMINISTRATOR,
            "The migrations that need an administrator are applied"
        );
        applied(alone, Some(LAST_MIGRATION_OF_AN_ADMINISTRATOR)).await?;
    }
    sqlx::query(WAIT_FOR_A_LOCK_AT_MOST)
        .execute(&mut *alone)
        .await?;
    given_to_the_owner(alone).await?;
    let left: Vec<Object> = sqlx::query_as(OBJECTS_OF_ANOTHER_OWNER)
        .fetch_all(&mut *alone)
        .await?;
    if !left.is_empty() {
        return Err(SchemaFailed::LeftWithAnotherOwner(
            left.iter().map(Object::named).collect(),
        ));
    }
    Ok(())
}

async fn migrate_alone(alone: &mut PgConnection) -> Result<(), SchemaFailed> {
    in_money(alone).await?;
    sqlx::query(BECOME_THE_OWNER).execute(&mut *alone).await?;
    let (_, user): (String, String) = sqlx::query_as(WHERE_AND_WHO).fetch_one(&mut *alone).await?;
    if user != OWNER {
        return Err(SchemaFailed::NotTheOwner(user));
    }
    owner_may_not_create_roles(alone).await?;
    held_for_migrations(alone).await?;
    if !done(alone, LAST_MIGRATION_OF_AN_ADMINISTRATOR).await? {
        return Err(SchemaFailed::BootstrapFirst);
    }
    let mut left: Vec<String> = sqlx::query_as::<_, Object>(OBJECTS_OF_ANOTHER_OWNER)
        .fetch_all(&mut *alone)
        .await?
        .iter()
        .map(Object::named)
        .collect();
    if sqlx::query_scalar::<_, bool>(DATABASE_OWNED_BY_ANOTHER)
        .fetch_one(&mut *alone)
        .await?
    {
        left.push(format!("DATABASE {DATABASE}"));
    }
    if !left.is_empty() {
        return Err(SchemaFailed::BootstrapNotFinished(left));
    }
    applied(alone, None).await?;
    Ok(())
}

async fn owner_lent(alone: &mut PgConnection) -> Result<(), sqlx::Error> {
    if sqlx::query_scalar::<_, bool>(MAY_NOT_ACT_AS_THE_OWNER)
        .fetch_one(&mut *alone)
        .await?
    {
        sqlx::query(OWNER_LENT).execute(&mut *alone).await?;
    }
    Ok(())
}

async fn may_connect_without_the_owner(alone: &mut PgConnection) -> Result<(), sqlx::Error> {
    if sqlx::query_scalar::<_, bool>(NEEDS_CONNECT_OF_ITS_OWN)
        .fetch_one(&mut *alone)
        .await?
    {
        sqlx::query(MAY_CONNECT_WITHOUT_THE_OWNER)
            .execute(&mut *alone)
            .await?;
    }
    Ok(())
}

async fn owner_given_back(alone: &mut PgConnection) -> Result<(), sqlx::Error> {
    may_connect_without_the_owner(alone).await?;
    if sqlx::query_scalar::<_, bool>(OWNER_LENT_TO_ITSELF)
        .fetch_one(&mut *alone)
        .await?
    {
        sqlx::query(OWNER_GIVEN_BACK).execute(&mut *alone).await?;
    }
    Ok(())
}

async fn owner_may_not_create_roles(alone: &mut PgConnection) -> Result<(), SchemaFailed> {
    if sqlx::query_scalar::<_, bool>(OWNER_MAY_CREATE_ROLES)
        .fetch_one(&mut *alone)
        .await?
    {
        return Err(SchemaFailed::OwnerMayCreateRoles);
    }
    Ok(())
}

async fn in_money(alone: &mut PgConnection) -> Result<(), SchemaFailed> {
    let (database, _): (String, String) =
        sqlx::query_as(WHERE_AND_WHO).fetch_one(&mut *alone).await?;
    if database != DATABASE {
        return Err(SchemaFailed::NotTheDatabase(database));
    }
    Ok(())
}

async fn done(alone: &mut PgConnection, version: i64) -> Result<bool, sqlx::Error> {
    if !sqlx::query_scalar::<_, bool>(HISTORY_EXISTS)
        .fetch_one(&mut *alone)
        .await?
    {
        return Ok(false);
    }
    sqlx::query_scalar(MIGRATION_DONE)
        .bind(version)
        .fetch_one(&mut *alone)
        .await
}

async fn given_to_the_owner(alone: &mut PgConnection) -> Result<(), SchemaFailed> {
    let found: Vec<Object> = sqlx::query_as(OBJECTS_OF_ANOTHER_OWNER)
        .fetch_all(&mut *alone)
        .await?;
    let of_an_extension: Vec<String> = found
        .iter()
        .filter(|object| object.of_an_extension)
        .map(Object::named)
        .collect();
    if !of_an_extension.is_empty() {
        return Err(SchemaFailed::OfAnExtension(of_an_extension));
    }
    let of_another: Vec<String> = found
        .iter()
        .filter(|object| !object.ours)
        .map(Object::named)
        .collect();
    if !of_another.is_empty() {
        return Err(SchemaFailed::OwnedByAnother(of_another));
    }
    let not_yet: Vec<String> = sqlx::query_scalar(NOT_YET_PROVISIONED)
        .fetch_all(&mut *alone)
        .await?;
    if !not_yet.is_empty() {
        return Err(SchemaFailed::NotYetProvisioned(not_yet));
    }
    if sqlx::query_scalar::<_, bool>(DATABASE_OWNED_BY_ANOTHER)
        .fetch_one(&mut *alone)
        .await?
    {
        given(alone, DATABASE_GIVEN).await?;
    }
    may_connect_without_the_owner(alone).await?;
    for object in &found {
        given(
            alone,
            &format!("ALTER {} {} OWNER TO {OWNER}", object.kind, object.name),
        )
        .await?;
    }
    if !found.is_empty() {
        info!(
            objects = found.len(),
            "The objects of the database {DATABASE} are given to {OWNER}"
        );
    }
    Ok(())
}

async fn given(alone: &mut PgConnection, statement: &str) -> Result<(), SchemaFailed> {
    let mut attempt = 1;
    loop {
        match sqlx::raw_sql(sqlx::AssertSqlSafe(statement.to_owned()))
            .execute(&mut *alone)
            .await
        {
            Err(failure) if lock_was_not_available(&failure) && attempt < OWNERSHIP_ATTEMPTS => {
                warn!(
                    attempt,
                    statement, "An object was not given to its owner in time, and is tried again"
                );
                attempt += 1;
                sleep(OWNERSHIP_PAUSE).await;
            }
            given => return given.map(drop).map_err(SchemaFailed::from),
        }
    }
}

fn lock_was_not_available(failure: &sqlx::Error) -> bool {
    failure
        .as_database_error()
        .and_then(|database| database.code())
        .is_some_and(|code| code == LOCK_NOT_AVAILABLE)
}

pub async fn ready_to_serve(pool: &PgPool) -> Result<(), SchemaFailed> {
    let (database, role): (String, String) = sqlx::query_as(WHERE_AND_WHO).fetch_one(pool).await?;
    if database != DATABASE {
        return Err(SchemaFailed::NotTheDatabase(database));
    }
    let too_much: Vec<String> = sqlx::query_scalar(WHAT_THE_SERVICE_HOLDS_TOO_MUCH_OF)
        .fetch_all(pool)
        .await?;
    if !too_much.is_empty() {
        return Err(SchemaFailed::HoldsTooMuch(role, too_much));
    }
    let not_migrated = not_migrated(pool).await?;
    if !not_migrated.is_empty() {
        return Err(SchemaFailed::NotMigrated(not_migrated));
    }
    Ok(())
}

async fn not_migrated(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    if !sqlx::query_scalar::<_, bool>(HISTORY_EXISTS)
        .fetch_one(pool)
        .await?
    {
        return Ok(vec!["no migration is applied".to_owned()]);
    }
    let history: BTreeMap<i64, (bool, Vec<u8>)> =
        sqlx::query_as::<_, (i64, bool, Vec<u8>)>(HISTORY)
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|(version, success, checksum)| (version, (success, checksum)))
            .collect();
    let known = migrations();
    let known: BTreeMap<i64, &[u8]> = known
        .iter()
        .filter(|migration| !migration.migration_type.is_down_migration())
        .map(|migration| (migration.version, migration.checksum.as_ref()))
        .collect();
    let newest_known = known.keys().max().copied().unwrap_or_default();
    let mut why = Vec::new();
    for (version, checksum) in &known {
        match history.get(version) {
            None => why.push(format!("{version} is not applied")),
            Some((false, _)) => why.push(format!("{version} failed")),
            Some((true, applied)) if applied.as_slice() != *checksum => {
                why.push(format!("{version} was applied with another checksum"))
            }
            Some(_) => {}
        }
    }
    for (version, (success, _)) in &history {
        if known.contains_key(version) {
            continue;
        }
        if !success {
            why.push(format!("{version} failed"));
        } else if *version < newest_known {
            why.push(format!(
                "{version} is unknown to this release and older than its newest"
            ));
        }
    }
    Ok(why)
}
