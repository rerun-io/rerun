---
title: Users and access
order: 400
description: Set up single sign-on for your team, sign in to Rerun DB, and give CI jobs and agents the permissions they need
---

## Set up single sign-on

Rerun DB connects to your company’s identity provider, such as Okta or Microsoft Entra ID, through a hosted single sign-on (SSO) service called [WorkOS](https://workos.com/docs/authkit/sso).
After you sign in with your work account, the Viewer, SDK, and CLI use OAuth 2.0 to obtain access tokens from WorkOS.

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<img class="diagram" src="https://static.rerun.io/6aeac94313fe6dd7fac2f3ff92ef34976837cc76_diagram-sso-organizations.svg" alt="Who manages each part of single sign-on for Rerun DB: your organization manages work accounts and access to the Rerun app through its identity provider, over SAML or OIDC. WorkOS hosts the SSO connection and issues access tokens to Rerun clients. Your Rerun DB deployment enforces Reader and Writer permissions.">
</figure>

During onboarding, you’ll be invited to provide your identity administrator’s email address.
Your administrator adds Rerun as an application in your identity provider and supplies the connection details.
Rerun uses those details to configure single sign-on for your deployment.

- **For Okta with SAML**, your administrator enters the supplied single sign-on URL and audience URI in Okta and provides the app’s metadata URL. [Okta SAML guide](https://workos.com/docs/integrations/okta-saml)
- **OpenID Connect (OIDC)** adds authentication to OAuth 2.0.
  Your administrator registers the supplied redirect URI with your identity provider.
  For a client-secret connection, they provide the app’s client ID and secret along with the provider’s discovery URL. [OIDC setup guide](https://workos.com/docs/integrations/oidc)

Your administrator assigns the Rerun app to the people or groups who should be able to sign in.
During SSO setup in WorkOS, map your identity provider’s groups to Rerun roles.
If you’re setting this up, make sure your own account belongs to a group mapped to **Admin** or another role that can manage SSO.

| Rerun role | What a user can do |
| --- | --- |
| Reader | Browse the catalog, open recordings in the Viewer, and query datasets. |
| Writer | Do everything a Reader can do, plus create and manage datasets and register recordings. |
| Admin | Manage your organization’s SSO connection and group-to-role mappings in the Rerun Customer Portal. |

Sign in to the [Rerun Customer Portal](https://portal.cloud.rerun.io/) and select **Manage SSO**.
This opens your organization’s settings in WorkOS, where you can update the connection and role mappings later.
If nobody in your organization sees **Manage SSO**, contact your Rerun team.

To check the setup, have a team member sign in and open your deployment.
Once your bucket is connected, a Writer can create a test dataset and register a known recording using the [registration example](onboarding.md#run-the-examples-on-rerun-db).

If an invitation is missing or expired, contact the Rerun team that set up your deployment.
That team can also help you remove a user or review tokens created for their jobs.

## Log in

To get the `rerun` command on your workstation, [install the standalone Viewer](../getting-started/install-rerun.md#viewer) or install the Python SDK with `pip install rerun-sdk`.
Then run the following command and sign in with your usual work account when the browser opens.

```sh
rerun auth login
```

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<picture><source media="(max-width: 480px)" srcset="https://static.rerun.io/10086e05cf514e67c5e30c0ea25ef8580c3e687f_diagram-sso-login-compact.svg"><img class="diagram" src="https://static.rerun.io/a91c97a25806d0a391e0ec1e2a37a1844c12b7ce_diagram-sso-login.svg" alt="From company sign-in to a Rerun DB request: your identity provider confirms who you are, WorkOS issues an access token to your client, the Viewer, SDK, or CLI sends the token with your request, and Rerun DB checks read and write permissions."></picture>
</figure>

The CLI, Python SDK, and native Viewer share the credentials stored on that machine.
You can also start sign-in from Python with `rerun.login()` or from the native Viewer's login button.
If your session expires, run `rerun auth login` again.

For the Web Viewer, open the URL Rerun gave your team and sign in there.
The Web Viewer keeps its credentials in your browser.

## Tokens for CI and agents

For an unattended job, sign in on your workstation and generate a token for the deployment the job will use.
The token identifies the user who generated it, and you can request only a permission granted to that user.
Use your deployment’s [API URL](onboarding.md#connect-to-rerun-db) in place of `rerun://api.example.cloud.rerun.io`.
For example, a training job that reads an existing dataset can use a read-only token valid for 30 days.

```sh
rerun auth generate-token \
  --server 'rerun://api.example.cloud.rerun.io' \
  --permission read \
  --expiration '30 days'
```

For an ingestion job that creates datasets or registers recordings, use `--permission read-write`.
Your sign-in must include the `read-write` permission to issue that token.
If a job must be read-only, use a `read` token from a non-admin identity.
Rerun DB grants write access to identities configured as administrators for your deployment.

Save the generated token in your job's secret store and expose it to the job as the `RERUN_DB_TOKEN` environment variable.
The Python SDK then picks it up when you construct a `CatalogClient`.
If your application reads the token directly from a secret store, pass it to the client along with your deployment URL.

snippet: howto/get_data_out[job_token]

Before the token expires, generate a replacement and update the job's secret.
If a token is exposed or you need to withdraw access early, contact the Rerun team operating your deployment.
