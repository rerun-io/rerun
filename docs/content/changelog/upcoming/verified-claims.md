---
title: Token verification returns verified claims
type: breaking
---

### Token verification returns verified claims

`re_auth::RedapProvider::verify` now returns `VerifiedClaims` instead of `Claims`.
If you previously matched on or serialized the returned `claims`, match on or serialize `&*claims` instead.
Token formats and verification rules are unchanged.
