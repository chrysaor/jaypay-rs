#[path = "schema_roles/payout_cutover.rs"]
mod payout_cutover;
mod support;

use std::{collections::HashMap, time::Duration};

use jaypay_common::{database::Database, metrics::Metrics};
use money_service::adapter::{
    persistence::migrations,
    schema::{SchemaFailed, bootstrap, migrate},
};
use sqlx::{Connection, PgConnection};
use support::{ADMINISTRATOR, MIGRATOR, POSTGRES, POSTGRES_TAG, SERVICE, free_port, of_the_stack};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{AccessMode, ExecCommand, IntoContainerPort, Mount, WaitFor},
    runners::AsyncRunner,
};
use uuid::Uuid;

const ADMINISTRATOR_OF_A_CLOUD: &str = "administrator_of_a_cloud";
const SERVER_LISTENS: &str = "listening on IPv4 address";
const REFUSED_PASSWORD: &str = "28P01";

fn generated() -> String {
    Uuid::new_v4().simple().to_string()
}

struct Server {
    container: ContainerAsync<GenericImage>,
    port: u16,
    signs_in: HashMap<&'static str, String>,
}

impl Server {
    async fn start() -> Self {
        let signs_in = HashMap::from([
            (ADMINISTRATOR, generated()),
            (SERVICE, generated()),
            (MIGRATOR, generated()),
        ]);
        let container = GenericImage::new(POSTGRES, POSTGRES_TAG)
            .with_wait_for(WaitFor::message_on_stderr(SERVER_LISTENS))
            .with_mapped_port(free_port(), 5432.tcp())
            .with_env_var("POSTGRES_USER", ADMINISTRATOR)
            .with_env_var("POSTGRES_PASSWORD", &signs_in[ADMINISTRATOR])
            .with_mount(
                Mount::bind_mount(of_the_stack("initdb.d"), "/docker-entrypoint-initdb.d")
                    .with_access_mode(AccessMode::ReadOnly),
            )
            .with_mount(
                Mount::bind_mount(
                    of_the_stack("create-databases.sh"),
                    "/usr/local/bin/create-databases.sh",
                )
                .with_access_mode(AccessMode::ReadOnly),
            )
            .with_startup_timeout(Duration::from_secs(120))
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        let server = Self {
            container,
            port,
            signs_in,
        };
        server.answers().await;
        server
    }

    async fn answers(&self) {
        for _ in 0..120 {
            if let Ok(connection) = self.connection(ADMINISTRATOR).await {
                connection.close().await.unwrap();
                return;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        panic!("PostgreSQL did not answer");
    }

    fn url(&self, role: &str) -> String {
        format!("postgres://{role}@127.0.0.1:{}/money", self.port)
    }

    async fn signed_in_with(
        &self,
        role: &str,
        password: &str,
    ) -> Result<PgConnection, sqlx::Error> {
        let options: sqlx::postgres::PgConnectOptions = self.url(role).parse().unwrap();
        PgConnection::connect_with(&options.password(password)).await
    }

    async fn connection(&self, role: &'static str) -> Result<PgConnection, sqlx::Error> {
        self.signed_in_with(role, &self.signs_in[role]).await
    }

    async fn database(&self, role: &'static str) -> Database {
        Database::connect(
            &self.url(role),
            Some(&self.signs_in[role]),
            &Metrics::default(),
        )
        .await
        .unwrap()
    }

    async fn provisioned(&self) {
        self.provisioned_by(ADMINISTRATOR).await;
    }

    async fn provisioned_by(&self, administrator: &'static str) {
        let mut run = self
            .container
            .exec(
                ExecCommand::new(["sh", "/usr/local/bin/create-databases.sh"]).with_env_vars([
                    ("PGUSER", administrator.to_owned()),
                    ("PGPASSWORD", self.signs_in[administrator].clone()),
                    ("SETTLEMENT_COPY_PASSWORD", generated()),
                    ("WALLET_DATABASE_PASSWORD", generated()),
                    ("MONEY_DATABASE_PASSWORD", self.signs_in[SERVICE].clone()),
                    ("MONEY_MIGRATOR_PASSWORD", self.signs_in[MIGRATOR].clone()),
                ]),
            )
            .await
            .unwrap();
        let said = String::from_utf8(run.stderr_to_vec().await.unwrap()).unwrap();
        assert_eq!(run.exit_code().await.unwrap(), Some(0), "{said}");
    }

    async fn scalar<T>(&self, query: &'static str) -> T
    where
        T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
    {
        let mut connection = self.connection(ADMINISTRATOR).await.unwrap();
        sqlx::query_scalar(query)
            .fetch_one(&mut connection)
            .await
            .unwrap()
    }

    async fn objects_of_another_owner(&self) -> Vec<String> {
        let mut connection = self.connection(ADMINISTRATOR).await.unwrap();
        sqlx::query_scalar(
            "SELECT c.relname::text FROM pg_class c \
             WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p', 'v', 'm', 'S') \
               AND c.relowner <> 'money_owner'::regrole \
             UNION ALL SELECT p.proname::text FROM pg_proc p \
             WHERE p.pronamespace = 'public'::regnamespace AND p.proowner <> 'money_owner'::regrole \
             UNION ALL SELECT d.datname::text FROM pg_database d \
             WHERE d.datname = 'money' AND d.datdba <> 'money_owner'::regrole",
        )
        .fetch_all(&mut connection)
        .await
        .unwrap()
    }

    async fn applied(&self) -> Vec<i64> {
        let mut connection = self.connection(ADMINISTRATOR).await.unwrap();
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")
            .fetch_all(&mut connection)
            .await
            .unwrap()
    }
}

fn embedded() -> Vec<i64> {
    migrations()
        .iter()
        .map(|migration| migration.version)
        .collect()
}

fn code_of(failure: &sqlx::Error) -> Option<String> {
    failure
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

#[tokio::test]
async fn an_empty_database_is_built_by_the_bootstrap_and_the_migrator_and_belongs_to_the_owner() {
    let server = Server::start().await;
    server.provisioned().await;
    server.provisioned().await;

    bootstrap(&server.database(ADMINISTRATOR).await)
        .await
        .unwrap();
    assert_eq!(
        server.applied().await,
        embedded()
            .into_iter()
            .filter(|version| *version <= 20)
            .collect::<Vec<_>>()
    );
    migrate(&server.database(MIGRATOR).await).await.unwrap();
    bootstrap(&server.database(ADMINISTRATOR).await)
        .await
        .unwrap();
    migrate(&server.database(MIGRATOR).await).await.unwrap();

    assert_eq!(server.applied().await, embedded());
    assert_eq!(
        server.objects_of_another_owner().await,
        Vec::<String>::new()
    );
    assert!(
        !server
            .scalar::<bool>("SELECT rolcreaterole FROM pg_roles WHERE rolname = 'money_owner'")
            .await
    );
}

async fn of_a_cloud(server: &mut Server) {
    let mut superuser = server.connection(ADMINISTRATOR).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE ROLE {ADMINISTRATOR_OF_A_CLOUD} LOGIN NOSUPERUSER CREATEDB CREATEROLE"
    )))
    .execute(&mut superuser)
    .await
    .unwrap();
    let given: Vec<String> = sqlx::query_scalar(
        "SELECT format('ALTER DATABASE %I OWNER TO %I', datname, $1::text) FROM pg_database \
         WHERE NOT datistemplate AND datname <> 'postgres'",
    )
    .bind(ADMINISTRATOR_OF_A_CLOUD)
    .fetch_all(&mut superuser)
    .await
    .unwrap();
    let signs_in = generated();
    let signs_in_with: String =
        sqlx::query_scalar("SELECT format('ALTER ROLE %I PASSWORD %L', $1::text, $2::text)")
            .bind(ADMINISTRATOR_OF_A_CLOUD)
            .bind(&signs_in)
            .fetch_one(&mut superuser)
            .await
            .unwrap();
    for statement in given.into_iter().chain([signs_in_with]) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
            .execute(&mut superuser)
            .await
            .unwrap();
    }
    server.signs_in.insert(ADMINISTRATOR_OF_A_CLOUD, signs_in);
    server.provisioned_by(ADMINISTRATOR_OF_A_CLOUD).await;
}

async fn the_cloud_may_act_as_the_owner(server: &Server) -> bool {
    let mut superuser = server.connection(ADMINISTRATOR).await.unwrap();
    sqlx::query_scalar(
        "SELECT pg_has_role($1::text, 'money_owner', 'USAGE') \
             OR pg_has_role($1::text, 'money_owner', 'SET')",
    )
    .bind(ADMINISTRATOR_OF_A_CLOUD)
    .fetch_one(&mut superuser)
    .await
    .unwrap()
}

async fn as_the_cloud(server: &Server, statements: &'static str) {
    let mut cloud = server.connection(ADMINISTRATOR_OF_A_CLOUD).await.unwrap();
    sqlx::raw_sql(statements).execute(&mut cloud).await.unwrap();
}

#[tokio::test]
async fn the_script_run_by_an_administrator_that_is_not_a_superuser_leaves_it_unable_to_act_as_the_owner()
 {
    let mut server = Server::start().await;
    of_a_cloud(&mut server).await;
    assert!(!the_cloud_may_act_as_the_owner(&server).await);

    server.provisioned_by(ADMINISTRATOR_OF_A_CLOUD).await;

    assert!(!the_cloud_may_act_as_the_owner(&server).await);
}

async fn bootstrapped_and_migrated(server: &Server) {
    bootstrap(&server.database(ADMINISTRATOR_OF_A_CLOUD).await)
        .await
        .unwrap();
    migrate(&server.database(MIGRATOR).await).await.unwrap();
    assert_eq!(server.applied().await, embedded());
    assert_eq!(
        server.objects_of_another_owner().await,
        Vec::<String>::new()
    );
    assert!(!the_cloud_may_act_as_the_owner(server).await);
}

#[tokio::test]
async fn an_administrator_that_is_not_a_superuser_prepares_a_database_again_and_again_and_gives_the_owner_back()
 {
    let mut server = Server::start().await;
    of_a_cloud(&mut server).await;

    bootstrapped_and_migrated(&server).await;
    server.provisioned_by(ADMINISTRATOR_OF_A_CLOUD).await;
    bootstrapped_and_migrated(&server).await;
}

#[tokio::test]
async fn a_database_restored_without_its_acl_must_be_provisioned_even_after_the_owner_changed() {
    let mut server = Server::start().await;
    of_a_cloud(&mut server).await;
    bootstrapped_and_migrated(&server).await;

    let role = ADMINISTRATOR_OF_A_CLOUD;
    let options: sqlx::postgres::PgConnectOptions = server.url(role).parse().unwrap();
    let mut cloud = PgConnection::connect_with(
        &options
            .database("postgres")
            .password(&server.signs_in[role]),
    )
    .await
    .unwrap();
    for sql in [
        "GRANT money_owner TO CURRENT_USER WITH INHERIT TRUE, SET TRUE",
        "ALTER DATABASE money RENAME TO money_copy",
        "CREATE DATABASE money TEMPLATE money_copy OWNER money_owner",
        "REVOKE money_owner FROM CURRENT_USER",
    ] {
        sqlx::query(sql).execute(&mut cloud).await.unwrap();
    }
    cloud.close().await.unwrap();
    server.provisioned_by(role).await;
    assert!(
        server
            .scalar::<bool>(
                "SELECT datacl IS NULL AND datdba = 'money_owner'::regrole FROM pg_database WHERE datname = 'money'",
            )
            .await
    );

    refused_until_repaired(&server, "PUBLIC may connect").await;
}

#[tokio::test]
async fn the_bootstrap_detects_partial_grants_after_the_owner_changed() {
    let mut server = Server::start().await;
    of_a_cloud(&mut server).await;
    bootstrapped_and_migrated(&server).await;
    as_the_cloud(
        &server,
        "GRANT money_owner TO CURRENT_USER WITH INHERIT TRUE, SET TRUE; \
         GRANT TEMPORARY ON DATABASE money TO PUBLIC; \
         REVOKE money_owner FROM CURRENT_USER",
    )
    .await;
    refused_until_repaired(&server, "PUBLIC may create temporary tables").await;
    as_the_cloud(
        &server,
        "GRANT money_owner TO CURRENT_USER WITH INHERIT TRUE, SET TRUE; \
         REVOKE CONNECT ON DATABASE money FROM money_service; \
         REVOKE money_owner FROM CURRENT_USER",
    )
    .await;
    refused_until_repaired(&server, "money_service may not connect").await;
}

async fn refused_until_repaired(server: &Server, reason: &str) {
    let role = ADMINISTRATOR_OF_A_CLOUD;
    for _ in 0..2 {
        let refused = bootstrap(&server.database(role).await).await.unwrap_err();
        assert!(
            matches!(&refused, SchemaFailed::NotYetProvisioned(found) if found == &[reason]),
            "{refused}"
        );
        assert!(!the_cloud_may_act_as_the_owner(server).await);
    }

    as_the_cloud(
        server,
        "GRANT money_owner TO CURRENT_USER WITH INHERIT TRUE, SET TRUE",
    )
    .await;
    server.provisioned_by(role).await;
    bootstrapped_and_migrated(server).await;
    server
        .connection(SERVICE)
        .await
        .unwrap()
        .close()
        .await
        .unwrap();
}

#[tokio::test]
async fn the_membership_of_the_owner_the_release_before_granted_the_administrator_is_taken_back_by_the_bootstrap()
 {
    let mut server = Server::start().await;
    of_a_cloud(&mut server).await;
    as_the_cloud(
        &server,
        "GRANT money_owner TO CURRENT_USER WITH INHERIT TRUE, SET TRUE",
    )
    .await;
    as_the_cloud(&server, "ALTER DATABASE money OWNER TO money_owner").await;

    bootstrapped_and_migrated(&server).await;
    server.provisioned_by(ADMINISTRATOR_OF_A_CLOUD).await;
    bootstrapped_and_migrated(&server).await;
}

#[tokio::test]
async fn a_bootstrap_of_an_administrator_that_is_not_a_superuser_gives_the_owner_back_when_it_fails()
 {
    let mut server = Server::start().await;
    of_a_cloud(&mut server).await;
    as_the_cloud(
        &server,
        "CREATE ROLE stranger NOLOGIN; \
         CREATE TABLE left_by_a_stranger (id int); \
         GRANT stranger TO CURRENT_USER WITH INHERIT FALSE, SET TRUE; \
         GRANT CREATE ON SCHEMA public TO stranger; \
         ALTER TABLE left_by_a_stranger OWNER TO stranger",
    )
    .await;

    let refused = bootstrap(&server.database(ADMINISTRATOR_OF_A_CLOUD).await)
        .await
        .unwrap_err();

    assert!(
        matches!(refused, SchemaFailed::OwnedByAnother(_)),
        "{refused}"
    );
    assert!(!the_cloud_may_act_as_the_owner(&server).await);
    as_the_cloud(
        &server,
        "SET ROLE stranger; DROP TABLE left_by_a_stranger; RESET ROLE",
    )
    .await;
    bootstrapped_and_migrated(&server).await;
}

#[tokio::test]
async fn a_failed_bootstrap_on_a_database_the_release_before_gave_away_leaves_the_administrator_able_to_run_it_again()
 {
    let mut server = Server::start().await;
    of_a_cloud(&mut server).await;
    as_the_cloud(
        &server,
        "GRANT money_owner TO CURRENT_USER WITH INHERIT TRUE, SET TRUE; \
         ALTER DATABASE money OWNER TO money_owner",
    )
    .await;
    as_the_cloud(
        &server,
        "CREATE ROLE stranger NOLOGIN; \
         CREATE TABLE left_by_a_stranger (id int); \
         GRANT stranger TO CURRENT_USER WITH INHERIT FALSE, SET TRUE; \
         GRANT CREATE ON SCHEMA public TO stranger; \
         ALTER TABLE left_by_a_stranger OWNER TO stranger",
    )
    .await;

    let refused = bootstrap(&server.database(ADMINISTRATOR_OF_A_CLOUD).await)
        .await
        .unwrap_err();

    assert!(
        matches!(refused, SchemaFailed::OwnedByAnother(_)),
        "{refused}"
    );
    assert!(!the_cloud_may_act_as_the_owner(&server).await);
    as_the_cloud(
        &server,
        "SET ROLE stranger; DROP TABLE left_by_a_stranger; RESET ROLE",
    )
    .await;
    bootstrapped_and_migrated(&server).await;
}

#[tokio::test]
async fn a_bootstrap_keeps_a_database_whose_provisioning_stopped_half_way_until_the_script_ran_again()
 {
    let mut server = Server::start().await;
    of_a_cloud(&mut server).await;
    as_the_cloud(&server, "GRANT CONNECT ON DATABASE money TO PUBLIC").await;

    let refused = bootstrap(&server.database(ADMINISTRATOR_OF_A_CLOUD).await)
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, SchemaFailed::NotYetProvisioned(found) if found == &["PUBLIC may connect"]),
        "{refused}"
    );
    assert!(!the_cloud_may_act_as_the_owner(&server).await);
    server.provisioned_by(ADMINISTRATOR_OF_A_CLOUD).await;
    bootstrapped_and_migrated(&server).await;
}

#[tokio::test]
async fn a_bootstrap_that_never_held_the_lock_takes_back_no_membership() {
    let mut server = Server::start().await;
    of_a_cloud(&mut server).await;
    as_the_cloud(
        &server,
        "GRANT money_owner TO CURRENT_USER WITH INHERIT TRUE, SET TRUE",
    )
    .await;
    let elsewhere = Database::connect(
        &format!(
            "postgres://{ADMINISTRATOR_OF_A_CLOUD}@127.0.0.1:{}/postgres",
            server.port
        ),
        Some(&server.signs_in[ADMINISTRATOR_OF_A_CLOUD]),
        &Metrics::default(),
    )
    .await
    .unwrap();

    let refused = bootstrap(&elsewhere).await.unwrap_err();

    assert!(
        matches!(refused, SchemaFailed::NotTheDatabase(_)),
        "{refused}"
    );
    assert!(the_cloud_may_act_as_the_owner(&server).await);
}

#[tokio::test]
async fn a_database_that_the_administrator_built_is_given_to_the_owner_and_migrated_on() {
    let server = Server::start().await;
    let administrator = server.database(ADMINISTRATOR).await;
    let mut before = migrations();
    before.migrations = before
        .migrations
        .iter()
        .filter(|migration| migration.version < 64)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    before.set_ignore_missing(true);
    before.run(administrator.pool()).await.unwrap();
    server.provisioned().await;

    bootstrap(&administrator).await.unwrap();
    migrate(&server.database(MIGRATOR).await).await.unwrap();

    assert_eq!(server.applied().await, embedded());
    assert_eq!(
        server.objects_of_another_owner().await,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn a_bootstrap_that_gave_away_part_of_the_database_ends_the_work_when_run_again() {
    let server = Server::start().await;
    server.provisioned().await;
    let mut administrator = server.connection(ADMINISTRATOR).await.unwrap();
    migrations().run(&mut administrator).await.unwrap();
    sqlx::raw_sql(
        "ALTER TABLE ledger_entry OWNER TO money_owner; \
         ALTER TABLE ledger_line OWNER TO money_owner",
    )
    .execute(&mut administrator)
    .await
    .unwrap();

    bootstrap(&server.database(ADMINISTRATOR).await)
        .await
        .unwrap();

    assert_eq!(
        server.objects_of_another_owner().await,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn the_migrator_refuses_a_database_the_bootstrap_has_not_prepared_and_names_it() {
    let server = Server::start().await;
    server.provisioned().await;

    let refused = migrate(&server.database(MIGRATOR).await).await.unwrap_err();

    assert!(matches!(refused, SchemaFailed::BootstrapFirst), "{refused}");
    assert!(refused.to_string().contains("money-service bootstrap"));
    assert!(
        server
            .scalar::<Option<String>>("SELECT to_regclass('public._sqlx_migrations')::text")
            .await
            .is_none()
    );
}

#[tokio::test]
async fn the_migrator_refuses_a_database_whose_bootstrap_stopped_half_way() {
    let server = Server::start().await;
    server.provisioned().await;
    let mut administrator = server.connection(ADMINISTRATOR).await.unwrap();
    migrations().run(&mut administrator).await.unwrap();
    sqlx::raw_sql(
        "ALTER DATABASE money OWNER TO money_owner; \
         ALTER TABLE _sqlx_migrations OWNER TO money_owner",
    )
    .execute(&mut administrator)
    .await
    .unwrap();

    let refused = migrate(&server.database(MIGRATOR).await).await.unwrap_err();

    assert!(
        matches!(refused, SchemaFailed::BootstrapNotFinished(_)),
        "{refused}"
    );
    assert!(refused.to_string().contains("money-service bootstrap"));
    assert!(refused.to_string().contains("ledger_entry"));
}

#[tokio::test]
async fn an_owner_that_may_create_roles_is_given_nothing_and_migrates_nothing() {
    let server = Server::start().await;
    server.provisioned().await;
    let mut administrator = server.connection(ADMINISTRATOR).await.unwrap();
    sqlx::raw_sql("ALTER ROLE money_owner CREATEROLE")
        .execute(&mut administrator)
        .await
        .unwrap();

    let refused = bootstrap(&server.database(ADMINISTRATOR).await)
        .await
        .unwrap_err();
    assert!(
        matches!(refused, SchemaFailed::OwnerMayCreateRoles),
        "{refused}"
    );
    assert!(
        !server
            .scalar::<bool>(
                "SELECT datdba = 'money_owner'::regrole FROM pg_database WHERE datname = 'money'"
            )
            .await
    );

    migrations().run(&mut administrator).await.unwrap();
    sqlx::raw_sql(
        "ALTER DATABASE money OWNER TO money_owner; \
         DO $$ DECLARE t record; BEGIN \
           FOR t IN SELECT c.oid::regclass AS name FROM pg_class c \
             WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p', 'v', 'm') LOOP \
             EXECUTE format('ALTER TABLE %s OWNER TO money_owner', t.name); \
           END LOOP; END $$",
    )
    .execute(&mut administrator)
    .await
    .unwrap();
    let refused = migrate(&server.database(MIGRATOR).await).await.unwrap_err();
    assert!(
        matches!(refused, SchemaFailed::OwnerMayCreateRoles),
        "{refused}"
    );
}

#[tokio::test]
async fn the_bootstrap_refuses_an_object_of_a_role_it_does_not_know() {
    let server = Server::start().await;
    server.provisioned().await;
    let mut administrator = server.connection(ADMINISTRATOR).await.unwrap();
    sqlx::raw_sql(
        "CREATE ROLE stranger NOLOGIN; \
         CREATE TABLE left_by_a_stranger (id int); \
         ALTER TABLE left_by_a_stranger OWNER TO stranger",
    )
    .execute(&mut administrator)
    .await
    .unwrap();

    let refused = bootstrap(&server.database(ADMINISTRATOR).await)
        .await
        .unwrap_err();

    assert!(
        matches!(refused, SchemaFailed::OwnedByAnother(_)),
        "{refused}"
    );
    assert!(refused.to_string().contains("left_by_a_stranger"));
}

#[tokio::test]
async fn the_roles_sign_in_only_with_their_own_password() {
    let server = Server::start().await;
    server.provisioned().await;

    for role in [SERVICE, MIGRATOR] {
        server
            .connection(role)
            .await
            .unwrap()
            .close()
            .await
            .unwrap();
        let wrong = server.signed_in_with(role, &generated()).await.unwrap_err();
        assert_eq!(code_of(&wrong).as_deref(), Some(REFUSED_PASSWORD), "{role}");
    }
    let swapped = server
        .signed_in_with(SERVICE, &server.signs_in[MIGRATOR])
        .await
        .unwrap_err();
    assert_eq!(code_of(&swapped).as_deref(), Some(REFUSED_PASSWORD));
    let mut service = server.connection(SERVICE).await.unwrap();
    let not_the_owner = sqlx::query("SET ROLE money_owner")
        .execute(&mut service)
        .await
        .unwrap_err();
    assert_eq!(code_of(&not_the_owner).as_deref(), Some("42501"));
}

#[tokio::test]
async fn a_membership_of_the_owner_beyond_the_migrator_becoming_it_is_taken_back() {
    let server = Server::start().await;
    server.provisioned().await;
    let mut administrator = server.connection(ADMINISTRATOR).await.unwrap();
    sqlx::raw_sql(
        "GRANT money_owner TO money_service WITH INHERIT TRUE, SET TRUE; \
         GRANT money_owner TO money_migrator WITH ADMIN TRUE, INHERIT TRUE; \
         GRANT money_migrator TO money_service WITH SET TRUE; \
         CREATE ROLE stranger NOLOGIN; \
         GRANT money_migrator TO stranger WITH SET TRUE",
    )
    .execute(&mut administrator)
    .await
    .unwrap();

    server.provisioned().await;

    let memberships: Vec<(String, bool, bool, bool)> = sqlx::query_as(
        "SELECT member::regrole::text, admin_option, inherit_option, set_option FROM pg_auth_members \
         WHERE roleid = 'money_owner'::regrole AND member <> current_user::regrole ORDER BY 1",
    )
    .fetch_all(&mut administrator)
    .await
    .unwrap();
    assert_eq!(memberships, vec![(MIGRATOR.to_owned(), false, false, true)]);
    let may_become_the_owner: Vec<String> = sqlx::query_scalar(
        "SELECT rolname::text FROM pg_roles \
         WHERE rolname <> current_user AND NOT rolsuper AND rolname NOT IN ('money_owner', 'money_migrator') \
           AND pg_has_role(oid, 'money_owner', 'SET') ORDER BY 1",
    )
    .fetch_all(&mut administrator)
    .await
    .unwrap();
    assert_eq!(may_become_the_owner, Vec::<String>::new());
}

#[tokio::test]
async fn a_password_changed_in_the_environment_replaces_the_old_one() {
    let mut server = Server::start().await;
    server.provisioned().await;
    let old = server.signs_in[SERVICE].clone();

    server.signs_in.insert(SERVICE, generated());
    server.provisioned().await;

    server
        .connection(SERVICE)
        .await
        .unwrap()
        .close()
        .await
        .unwrap();
    let refused = server.signed_in_with(SERVICE, &old).await.unwrap_err();
    assert_eq!(code_of(&refused).as_deref(), Some(REFUSED_PASSWORD));
}
