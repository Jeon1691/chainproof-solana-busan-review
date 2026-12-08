#!/usr/bin/env python3
"""Generate local demo identities and runtime files in a private directory."""

import argparse
import json
import os
from pathlib import Path
import secrets
import uuid
from urllib.parse import urlparse


def put(root, filename, content, mode=0o444):
    with (root / filename).open("x", encoding="utf8") as stream:
        stream.write(content)
    (root / filename).chmod(mode)


def sql(value):
    return "'" + value.replace("'", "''") + "'"


def origin(value):
    parsed = urlparse(value)
    if (
        not parsed.hostname
        or parsed.username is not None
        or parsed.password is not None
        or parsed.path not in ("", "/")
        or parsed.query
        or parsed.fragment
        or (parsed.scheme != "https" and not (
            parsed.scheme == "http" and parsed.hostname in ("localhost", "127.0.0.1", "::1")
        ))
    ):
        raise argparse.ArgumentTypeError("use an HTTPS origin or loopback HTTP origin")
    return value.rstrip("/")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--directory", type=Path, default=Path(".deploy-secrets"))
    parser.add_argument("--web-origin", type=origin, default="http://localhost:3000")
    parser.add_argument("--identity-origin", type=origin, default="http://localhost:8180")
    parser.add_argument("--rpc-url-file", type=Path)
    options = parser.parse_args()
    os.umask(0o077)
    root = options.directory
    root.mkdir(mode=0o700)
    realms = root / "realms"
    realms.mkdir(mode=0o755)
    realms.chmod(0o755)
    (root / "cloudflared").mkdir(mode=0o700)

    for name in ("db_admin_password", "db_runtime_password", "db_migration_password", "idp_db_password"):
        put(root, name, secrets.token_urlsafe(30))
    for suffix, role in (("runtime", "chainproof_runtime"), ("migration", "chainproof_owner")):
        password = (root / f"db_{suffix}_password").read_text()
        put(root, f"db_{suffix}_url", f"postgresql://{role}:{password}@postgres/chainproof")
    # An empty file starts offline replay with no dependency on the external RPC.
    put(root, "solana_rpc_url", options.rpc_url_file.read_text().strip() if options.rpc_url_file else "")

    layout = (
        ("chainproof-demo", "부산 에너지 설비", "busan-demo"),
        ("harbor-demo", "항만 설비 감사", "busan-private"),
    )
    seed = [
        "BEGIN;",
        """INSERT INTO projects (id,config,public_demo)
           SELECT 'busan-private', config || '{"projectId":"busan-private","publicDemo":false,"cluster":"localnet",
            "program":"11111111111111111111111111111111","projectAccount":"11111111111111111111111111111111",
            "vaultAccount":"11111111111111111111111111111111","sources":[],"auditAccounts":[],
            "initialVaultBalance":0}'::jsonb,false
           FROM projects WHERE id='busan-demo'
           ON CONFLICT (id) DO NOTHING;""",
    ]
    credentials = {}
    for organization, name, project in layout:
        oidc_source = f"{options.identity_origin}/realms/{organization}"
        seed.extend([
            f"INSERT INTO organizations (id,name,discoverable) VALUES ({sql(organization)},{sql(name)},true) ON CONFLICT DO NOTHING;",
            f"INSERT INTO identity_providers (organization_id,issuer,client_id) VALUES ({sql(organization)},{sql(oidc_source)},'chainproof-web') ON CONFLICT DO NOTHING;",
            f"INSERT INTO identity_projects (organization_id,project_id) VALUES ({sql(organization)},{sql(project)}) ON CONFLICT DO NOTHING;",
            f"INSERT INTO teams (organization_id,id,name) VALUES ({sql(organization)},'operations','사업 운영') ON CONFLICT DO NOTHING;",
            f"INSERT INTO project_teams (organization_id,project_id,team_id) VALUES ({sql(organization)},{sql(project)},'operations') ON CONFLICT DO NOTHING;",
        ])
        users = []
        credentials[organization] = {}
        for login, roles in (
            ("admin", ["org_admin"]),
            ("review-admin", ["org_admin"]),
            ("requester", ["requester", "executor"]),
            ("approver", ["approver"]),
            ("executor", ["executor"]),
            ("auditor", ["auditor"]),
            ("viewer", ["viewer"]),
        ):
            subject = str(uuid.uuid4())
            user_id = f"{organization}-{login}"
            password = secrets.token_urlsafe(24)
            credentials[organization][login] = password
            users.append({
                "id": subject,
                "username": login,
                "firstName": "ChainProof",
                "lastName": login,
                "email": f"{login}@{organization}.example",
                "emailVerified": True,
                "enabled": True,
                "credentials": [{"type": "password", "value": password, "temporary": False}],
            })
            seed.extend([
                f"INSERT INTO users (id) VALUES ({sql(user_id)}) ON CONFLICT DO NOTHING;",
                f"INSERT INTO user_identities (issuer,subject,user_id) VALUES ({sql(oidc_source)},{sql(subject)},{sql(user_id)}) ON CONFLICT DO NOTHING;",
                f"INSERT INTO organization_memberships (organization_id,user_id) VALUES ({sql(organization)},{sql(user_id)}) ON CONFLICT DO NOTHING;",
                f"INSERT INTO team_memberships (organization_id,team_id,user_id) VALUES ({sql(organization)},'operations',{sql(user_id)}) ON CONFLICT DO NOTHING;",
            ])
            for role in roles:
                scope = "NULL" if role == "org_admin" else sql(project)
                grant_id = f"seed-{user_id}-{role}"
                seed.append(
                    "WITH granted AS ("
                    "INSERT INTO role_grants (id,organization_id,user_id,project_id,role,reason) "
                    f"VALUES ({sql(grant_id)},{sql(organization)},{sql(user_id)},{scope},{sql(role)},'Demo initialization') "
                    "ON CONFLICT DO NOTHING RETURNING id) "
                    "INSERT INTO auth_audit (organization_id,actor_id,action,subject_id,details) "
                    f"SELECT {sql(organization)},{sql(user_id)},'demo.bootstrap',id,"
                    f"jsonb_build_object('role',{sql(role)}) FROM granted;"
                )

        realm = {
            "realm": organization,
            "enabled": True,
            "registrationAllowed": False,
            "resetPasswordAllowed": False,
            "bruteForceProtected": True,
            "sslRequired": "external" if options.identity_origin.startswith("https://") else "none",
            "clients": [{
                "clientId": "chainproof-web",
                "publicClient": True,
                "protocol": "openid-connect",
                "standardFlowEnabled": True,
                "directAccessGrantsEnabled": False,
                "implicitFlowEnabled": False,
                "redirectUris": [f"{options.web_origin}/auth/callback"],
                "attributes": {"pkce.code.challenge.method": "S256"},
            }],
            "users": users,
        }
        put(realms, f"{organization}-realm.json", json.dumps(realm, indent=2) + "\n")
    put(root, "identity.sql", "\n".join(seed + ["COMMIT;"]) + "\n", 0o600)
    put(root, "demo-accounts.json", json.dumps(credentials, indent=2) + "\n", 0o600)
    print(f"Demo configuration created at {root}")


if __name__ == "__main__":
    main()
