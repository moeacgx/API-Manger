CREATE TABLE catalog_site_api_connections (
    site_id text PRIMARY KEY REFERENCES catalog_sites(id),
    version bigint NOT NULL CHECK (version BETWEEN 1 AND 9007199254740991),
    api_base_url text NOT NULL CHECK (length(api_base_url) BETWEEN 1 AND 300),
    method text NOT NULL CHECK (method IN ('account','authorized','key')),
    sealed bytea NOT NULL CHECK (octet_length(sealed) BETWEEN 33 AND 8224),
    verified_at timestamptz NOT NULL
);

CREATE SEQUENCE catalog_site_api_grant_generation;
CREATE TABLE catalog_site_api_grants (
    site_id text NOT NULL REFERENCES catalog_sites(id),
    api_base_url text NOT NULL CHECK (length(api_base_url) BETWEEN 1 AND 300),
    platform text NOT NULL CHECK (platform IN ('sub2api','new_api','openai_compatible')),
    method text NOT NULL,
    expected_user_id bigint,
    proof_token_id bigint,
    permission_reference text NOT NULL CHECK (length(permission_reference) BETWEEN 1 AND 128),
    expires_at timestamptz NOT NULL,
    enabled boolean NOT NULL DEFAULT true,
    generation bigint NOT NULL DEFAULT nextval('catalog_site_api_grant_generation') UNIQUE,
    PRIMARY KEY (site_id, api_base_url, method),
    CHECK (
        (platform = 'sub2api' AND method = 'account' OR platform IN ('new_api','openai_compatible') AND method = 'key')
           AND expected_user_id IS NULL AND proof_token_id IS NULL
        OR platform = 'new_api' AND method = 'authorized'
           AND expected_user_id IS NOT NULL AND expected_user_id > 0
           AND proof_token_id IS NOT NULL AND proof_token_id > 0
    )
);

CREATE TABLE catalog_site_api_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    actor_id bigint NOT NULL REFERENCES access_users(id),
    site_id text NOT NULL REFERENCES catalog_sites(id),
    operation text NOT NULL CHECK (operation IN ('test','save')),
    result text NOT NULL CHECK (result IN ('verified','upstream_verification_required','credential_rejected','connection_unverified','connection_unavailable','committed')),
    connection_version bigint NOT NULL CHECK (connection_version >= 0),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
