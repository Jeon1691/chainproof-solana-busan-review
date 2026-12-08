#!/bin/sh
set -eu
runtime_password=$(cat /run/secrets/db_runtime_password)
migration_password=$(cat /run/secrets/db_migration_password)
idp_password=$(cat /run/secrets/idp_db_password)
psql -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname "$POSTGRES_DB" \
  -v runtime_password="$runtime_password" -v migration_password="$migration_password" \
  -v idp_password="$idp_password" <<'SQL'
CREATE ROLE chainproof_owner LOGIN PASSWORD :'migration_password';
CREATE ROLE chainproof_runtime LOGIN PASSWORD :'runtime_password';
CREATE ROLE chainproof_idp LOGIN PASSWORD :'idp_password';
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
GRANT CONNECT ON DATABASE chainproof TO chainproof_runtime, chainproof_owner;
GRANT USAGE ON SCHEMA public TO chainproof_runtime;
GRANT CREATE, USAGE ON SCHEMA public TO chainproof_owner;
ALTER DEFAULT PRIVILEGES FOR ROLE chainproof_owner IN SCHEMA public
  GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO chainproof_runtime;
ALTER DEFAULT PRIVILEGES FOR ROLE chainproof_owner IN SCHEMA public
  GRANT USAGE, SELECT ON SEQUENCES TO chainproof_runtime;
CREATE DATABASE chainproof_idp OWNER chainproof_idp;
REVOKE ALL ON DATABASE chainproof_idp FROM PUBLIC;
SQL
