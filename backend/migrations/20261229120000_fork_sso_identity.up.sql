-- Not part of upstream Windmill. Binds an account to the identity of its SSO provider, so that
-- a changed or reused email address at the provider does not open someone else's account.
CREATE TABLE fork_sso_identity (
    issuer TEXT NOT NULL,
    subject TEXT NOT NULL,
    email VARCHAR(255) NOT NULL REFERENCES password (email) ON UPDATE CASCADE ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (issuer, subject),
    UNIQUE (issuer, email)
);
