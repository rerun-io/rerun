---
title: Users and access
order: 400
description: Set up single sign-on for your team, sign in to Rerun DB, and give CI jobs and agents the permissions they need
---

## Set up single sign-on

Rerun DB connects to your company’s identity provider, such as Okta or Microsoft Entra ID, through a hosted single sign-on (SSO) service called [WorkOS](https://workos.com/docs/authkit/sso).
After you sign in with your work account, the Viewer, SDK, and CLI use OAuth 2.0 to obtain access tokens from WorkOS.

<style>
.hub-sso-map { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); column-gap: clamp(.75rem, 4%, 2rem); }
.hub-sso-map .party { display: grid; grid-template-rows: 1fr auto; }
.hub-sso-map .panel { padding: clamp(.7rem, 2.5%, 1.2rem); border: 1px solid color-mix(in srgb, var(--accent) 55%, var(--color-border, GrayText)); border-radius: 8px; background: color-mix(in srgb, var(--accent) 4%, var(--color-bg, Canvas)); }
.hub-sso-map .owner { display: block; margin-bottom: .4rem; color: color-mix(in srgb, var(--accent) 65%, var(--color-fg, CanvasText)); font-size: .85rem; font-weight: 600; }
.hub-sso-map strong { display: block; font-size: 1.05rem; line-height: 1.3; }
.hub-sso-map .detail { display: block; margin-top: .2rem; color: var(--color-muted, CanvasText); font-size: .93rem; line-height: 1.4; }
.hub-sso-map .connection { position: relative; display: grid; justify-items: center; align-items: center; min-height: 3.2rem; text-align: center; }
.hub-sso-map .connection::before { content: ""; position: absolute; inset-block: 0; left: 50%; border-left: 1px solid var(--color-muted, GrayText); }
.hub-sso-map .connection span { position: relative; padding: .1rem .4rem; color: var(--color-muted, CanvasText); background: var(--color-bg, Canvas); font-size: .85rem; line-height: 1.3; }
.hub-sso-map .service { --accent: var(--color-token-keyword, CanvasText); grid-column: 1 / -1; text-align: center; }
</style>

<figure class="hub-sso-map" aria-label="Who manages each part of single sign-on for Rerun DB">
  <div class="party" style="--accent: var(--color-token-string, CanvasText)">
    <div class="panel"><span class="owner">Your organization</span><strong>Identity provider</strong><span class="detail">Manages work accounts and access to the Rerun app</span></div>
    <div class="connection"><span>SAML or OIDC</span></div>
  </div>
  <div class="party" style="--accent: var(--color-fg, CanvasText)">
    <div class="panel"><span class="owner">Rerun</span><strong>Your Rerun DB deployment</strong><span class="detail">Enforces Reader and Writer permissions</span></div>
    <div class="connection"><span>WorkOS access token</span></div>
  </div>
  <div class="panel service"><strong>WorkOS</strong><span class="detail">Hosts your SSO connection and issues access tokens to Rerun clients</span></div>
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

<style>
.hub-sso { container-type: inline-size; --icon: 2.6rem; --gap: 1.25rem; --line: var(--color-muted, GrayText); }
.hub-sso ol { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: var(--gap); list-style: none; margin: 0; padding: 1.25rem; border: 1px solid var(--color-border, GrayText); border-radius: 8px; }
.hub-sso li { position: relative; margin: 0; padding: 0; }
.hub-sso svg { display: block; box-sizing: border-box; width: var(--icon); height: var(--icon); padding: .5rem; border: 1px solid currentColor; border-radius: 9px; color: var(--accent, var(--color-fg, CanvasText)); background: color-mix(in srgb, currentColor 6%, transparent); fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; }
.hub-sso strong { display: block; margin: .6rem 0 .15rem; font-size: 1rem; line-height: 1.3; }
.hub-sso span { display: block; color: var(--color-muted, CanvasText); font-size: .93rem; line-height: 1.4; }
.hub-sso li:not(:last-child)::before,
.hub-sso li:not(:last-child)::after { content: ""; position: absolute; top: calc(var(--icon) / 2); right: calc(.45rem - var(--gap)); }
.hub-sso li:not(:last-child)::before { left: calc(var(--icon) + .45rem); border-top: 1px solid var(--line); }
.hub-sso li:not(:last-child)::after { width: .4rem; height: .4rem; border: solid var(--line); border-width: 1px 1px 0 0; transform: translateY(-45%) rotate(45deg); }
@container (max-width: 35rem) {
  .hub-sso ol { grid-template-columns: 1fr; }
  .hub-sso li { display: grid; grid-template-columns: var(--icon) 1fr; gap: .9rem; align-items: start; }
  .hub-sso strong { margin-top: 0; }
  .hub-sso li:not(:last-child)::before,
  .hub-sso li:not(:last-child)::after { left: calc(var(--icon) / 2); right: auto; top: auto; bottom: calc(.35rem - var(--gap)); }
  .hub-sso li:not(:last-child)::before { top: calc(var(--icon) + .35rem); border: 0; border-left: 1px solid var(--line); }
  .hub-sso li:not(:last-child)::after { transform: translateX(-45%) rotate(135deg); }
}
</style>

<figure class="hub-sso" aria-label="From company sign-in to a Rerun DB request">
<ol role="list">
  <li style="--accent: var(--color-token-string)">
    <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 2.5 20 6v5c0 5-3.3 8.4-8 10.5C7.3 19.4 4 16 4 11V6z"/><path d="m8.5 11.5 2.5 2.5 4.5-5"/></svg>
    <div><strong>Identity provider</strong><span>Confirms who you are</span></div>
  </li>
  <li style="--accent: var(--color-token-keyword)">
    <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 6h16v4a2 2 0 0 0 0 4v4H4v-4a2 2 0 0 0 0-4z"/><path d="M14.5 8.5v1m0 2v1m0 2v1"/></svg>
    <div><strong>WorkOS</strong><span>Issues an access token to your client</span></div>
  </li>
  <li>
    <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="2.5" y="4.5" width="19" height="15" rx="2"/><path d="m6 9 3 3-3 3m6 0h4"/></svg>
    <div><strong>Viewer, SDK, or CLI</strong><span>Sends the token with your request</span></div>
  </li>
  <li>
    <svg viewBox="0 0 24 24" aria-hidden="true"><ellipse cx="12" cy="5.5" rx="8" ry="3"/><path d="M4 5.5v12c0 4 16 4 16 0v-12M4 11.5c0 4 16 4 16 0"/></svg>
    <div><strong>Rerun DB</strong><span>Checks read and write permissions</span></div>
  </li>
</ol>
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
