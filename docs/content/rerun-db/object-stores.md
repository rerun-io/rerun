---
title: Object stores
order: 100
description: Which object stores Rerun DB supports, and how to set up your bucket for access, direct Web Viewer reads, and uploads
---

Rerun DB indexes recordings in your object store. <!-- TODO(RR-6462): update this Rerun DB description to the new branding -->
You own the recordings and control which bucket and prefixes Rerun DB can read.

## Connect your object store

The Rerun team can help connect your object stores and verify access with a sample RRD URL.
Once access is in place, a single dataset can include recordings from any of those stores.
For recordings on your local disk, you can also [upload to S3 with the Rerun SDK](#upload-a-local-rrd-with-the-sdk).

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<img class="diagram" src="https://static.rerun.io/eb4066a5e65a9b5864256270d14aff1cc642bf51_diagram-object-stores.svg" alt="A Rerun DB deployment reads recordings from Amazon S3, Google Cloud Storage, and Azure Blob Storage.">
</figure>

During registration, Rerun DB reads recording metadata to build its index without downloading the whole RRD.

The index points to byte ranges in the original RRD.
While the recording is registered, its URL needs to serve the same contents so those ranges still identify the right chunks.
If you need to move or update a recording, [unregister it and register its replacement](../manage/catalog-object-model.md#managing-segment-layers-with-the-python-catalog-api).

| Object Store | Providing access to Rerun DB |
| --- | --- |
| Amazon S3 | Give Rerun the bucket name, region, and prefix. [Grant your deployment’s AWS role read access](#grant-access-to-an-aws-role) and register URLs such as `s3://my-bucket/recordings/run-01.rrd`. |
| Google Cloud Storage | [Grant the Google service account access](#grant-access-to-a-google-service-account) to read objects and sign URLs. Register recordings using `gs://my-bucket/recordings/run-01.rrd`. |
| Azure Blob Storage | [Grant your deployment’s Azure identity access](#azure-container-access) to the recording container. Register the full blob URL, such as `https://myaccount.blob.core.windows.net/recordings/run-01.rrd`. |

### S3-compatible object stores

- **Registration.** Rerun DB needs read access to the RRDs.
  It signs requests with an access key ID and secret access key that you create in your store.
  Give the key read-only access to the recording bucket, so Rerun DB can read the RRDs.
  Share the key with the Rerun team over a secure channel.
  The endpoint must support byte-range `GET` requests, including suffix ranges (`bytes=-N`).
  Rerun DB uses suffix ranges to read the RRD footer during registration.
  If you register a whole prefix, also grant permission to list the objects under that prefix.
- **Direct reads.** Clients reading directly from your bucket need presigned `GET` URLs.
  For the Web Viewer, configure the bucket to allow the Viewer’s origin and expose the `Content-Range` response header. [CORS configuration](#cors)
- **Conditional reads.** Prefer a store that returns strong `ETag` values and honors `If-Match` on `GET` requests.
  This lets a reader detect when a recording has been overwritten since registration.
- **[SDK uploads](#upload-a-local-rrd-with-the-sdk).** The store must honor `If-None-Match: *` on single-request uploads (`PutObject`) and when completing multipart uploads (`CompleteMultipartUpload`).
  This prevents a staged upload from overwriting an existing object. [S3 conditional writes](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html)
  Dataset write methods such as `write_segments()` generate a fresh object key for each upload, so collisions are unlikely.
  If you call `client.stage()` directly, choose an unused key.
- **[Catalog tables](../manage/catalog-tables.md).** The default [storage location](../manage/storage-locations.md) for tables must be writable and S3-compatible: Rerun DB does not create tables in Google Cloud Storage locations. <!-- TODO(RR-6355): state this for any storage location once `create_table(storage_location=)` is public -->
  The store must honor `If-None-Match: *` on `PutObject` and list objects in lexical key order.
  Each table commit relies on the header: on a store that ignores it, concurrent writers silently overwrite each other.

| Object Store | Providing access to Rerun DB |
| --- | --- |
| Cloudflare R2 | Provide the bucket name and your account’s S3 API endpoint. Create an [R2 API token](https://developers.cloudflare.com/r2/api/tokens/) with **Object Read only** permission for the bucket, and use its access key ID and secret access key. R2 uses `auto` as the signing region. [Cloudflare R2 endpoints](https://developers.cloudflare.com/r2/api/s3/api/) |
| Backblaze B2 | Provide the bucket name and region. Create a B2 application key with **Read Only** access to the bucket, and use its key ID and application key. The S3 endpoint has the form `https://s3.<region>.backblazeb2.com`. [Backblaze B2 endpoints](https://www.backblaze.com/docs/cloud-storage-call-the-s3-compatible-api) |
| Other S3-compatible stores | Provide the endpoint and signing region, and create an access key ID and secret access key with read-only access to the bucket, so you can verify registration and playback with a recording from your deployment. |

### Request rates and regions

Rerun deploys the database on AWS by default and works with you to [choose a region near your recordings](overview.md#regions-and-data-residency).
If your bucket is in another cloud or AWS region, accessing it from Rerun DB can add latency and your storage provider may charge egress fees for the transfer.

Fetching chunks in parallel can generate many small byte-range requests per second, even when the total amount of data read is modest.
When [sizing your deployment](scaling.md#sizing-your-deployment), share your expected number of concurrent readers and your bucket’s request-rate limits with Rerun.

### Register from a named storage location

For S3-compatible stores, use `s3://bucket/key` as the recording URL.
The storage location name tells Rerun DB which endpoint and credentials to use.
Start with the [registration example](onboarding.md#run-the-examples-on-rerun-db) and pass the name Rerun gives you in place of `robots`.

snippet: howto/get_data_out[register_storage_location]

### Grant access to an AWS role

Ask Rerun for the IAM role ARN for your organization.
Add the following statements to your bucket policy, substituting your bucket name, recording prefix, and the supplied role ARN.
The first statement lets Rerun DB discover objects under the prefix and the second lets it read those objects.

```json
{
  "Version": "2012-10-17",
  "Statement": [
    {
      "Sid": "ListRecordings",
      "Effect": "Allow",
      "Principal": { "AWS": "<rerun-role-arn>" },
      "Action": "s3:ListBucket",
      "Resource": "arn:aws:s3:::my-bucket",
      "Condition": { "StringLike": { "s3:prefix": ["recordings/", "recordings/*"] } }
    },
    {
      "Sid": "ReadRecordings",
      "Effect": "Allow",
      "Principal": { "AWS": "<rerun-role-arn>" },
      "Action": "s3:GetObject",
      "Resource": "arn:aws:s3:::my-bucket/recordings/*"
    }
  ]
}
```

If you encrypt the recordings with a customer-managed KMS key, the role also needs permission to decrypt them with that key.
Registration only requires read access.

### Grant access to a Google service account

Your Rerun DB deployment uses workload identity to authenticate as a Google service account.
Grant the service account the Storage Object Viewer role on the recording bucket.
For example, substitute your bucket and service account in this command:

```sh
gcloud storage buckets add-iam-policy-binding gs://my-bucket \
  --member="serviceAccount:hub-reader@my-project.iam.gserviceaccount.com" \
  --role="roles/storage.objectViewer"
```

Direct reads also require permission to sign short-lived URLs.
For a service account that signs as itself, grant it a role containing `iam.serviceAccounts.signBlob` on its own service-account resource.
A custom role can grant just that permission.
If registration works but signing fails with a `403` mentioning `signBlob`, check this service-account binding. [Google Cloud signed URL permissions](https://cloud.google.com/storage/docs/access-control/signing-urls-with-helpers)

### Azure container access

Give Rerun the storage account and container name, and ask which Microsoft Entra identity your deployment will use.
Assign **Storage Blob Data Reader** to that identity on the container.
For direct reads using signed URLs, grant **Storage Blob Delegator** on the storage account so the same identity can request a user delegation key. [Azure delegation key permissions](https://learn.microsoft.com/en-us/rest/api/storageservices/get-user-delegation-key#authorization)

<a id="verify-hub-can-read-a-recording"></a>

### Verify Rerun DB can read a recording

Use the [registration example](onboarding.md#run-the-examples-on-rerun-db) with the full URL of a known RRD and wait for registration to complete.
If registration reports access denied, check the identity, bucket name, and prefix in the grant.
Then open the segment in your Web Viewer and scrub through it.
If playback works but the browser warns that it could not read the recording directly, check the bucket's CORS settings below.

<!-- The Viewer links to the `#cors` anchor from an error message. -->

## CORS

When opening a recording, the Viewer can use a presigned URL from Rerun DB to read the recording footer directly from your bucket.
Native clients such as the desktop Viewer and SDKs can use these URLs without browser CORS settings.
The Web Viewer runs in a browser, so the browser's same-origin policy blocks it from reading the bucket directly, unless the bucket opts in through CORS.

If the browser blocks the footer request, the Web Viewer can still open recordings whose manifests fit in a response from Rerun DB.
If a recording with a large manifest fails to open, check that your bucket allows the Web Viewer’s origin.

### What to configure

Allow the origins from which your users open the Web Viewer.

* Your deployment’s [Web Viewer origin](onboarding.md#connect-to-rerun-db), for example `https://example.cloud.rerun.io`.
* `https://rerun.com`, for `https://rerun.com/viewer?url=rerun://…` links.
* `https://app.rerun.io`, if you [embed](../integrations/embed-web.md) `app.rerun.io` in an `<iframe>`.
* The origin of any Web Viewer you host yourself.

The bucket needs a CORS configuration that allows each origin you open the Web Viewer from to read.
If your bucket already allows `https://rerun.io`, add `https://rerun.com` for direct reads from the new Viewer origin.
If the Web Viewer warns that it failed to read an RRD footer directly from the bucket, its origin is most likely missing from this list.

What the Viewer sends and reads:

* Ranged `GET`s with a `Range` header, plus `If-Match` when the dataset carries an `ETag`.
  The `If-Match` header triggers an `OPTIONS` preflight, which the browser can cache for `MaxAgeSeconds`.
* Expose `Content-Range` so the Viewer can verify that it received the requested bytes.
  A successful HTTP request can still produce an invalid range error if the browser hides that header.

Save the example below as `cors.json`, substituting your origins and retaining any existing rules used by other applications.
If your application [uploads recordings from a browser](#browser-uploads), replace `https://uploader.example.com` in the second rule with the application's origin.
Otherwise, omit the second rule.

```json
{
  "CORSRules": [
    {
      "AllowedOrigins": ["https://example.cloud.rerun.io", "https://rerun.com", "https://rerun.io", "https://app.rerun.io"],
      "AllowedMethods": ["GET", "HEAD"],
      "AllowedHeaders": ["Range", "If-Match"],
      "ExposeHeaders": ["Content-Range", "ETag", "Last-Modified", "Accept-Ranges"],
      "MaxAgeSeconds": 3600
    },
    {
      "AllowedOrigins": ["https://uploader.example.com"],
      "AllowedMethods": ["PUT"],
      "AllowedHeaders": ["If-None-Match"],
      "ExposeHeaders": ["ETag"]
    }
  ]
}
```

```sh
aws s3api put-bucket-cors --bucket my-bucket --cors-configuration file://cors.json
```

S3 allows one `*` wildcard per origin (`https://*.cloud.rerun.io`), but prefer explicit origins.

For direct Web Viewer reads from Google Cloud Storage, save the following rule in `gcs-cors.json` and replace the example origin with your Web Viewer’s origin.
Include any other rules you want to keep in the same file.

```json
[
  {
    "origin": ["https://example.cloud.rerun.io"],
    "method": ["GET", "HEAD"],
    "responseHeader": ["Range", "If-Match", "Content-Range", "ETag", "Last-Modified", "Accept-Ranges"],
    "maxAgeSeconds": 3600
  }
]
```

```sh
gcloud storage buckets update gs://my-bucket --cors-file=gcs-cors.json
```

The Google Cloud CLI expects an array of CORS rules. [Google Cloud CORS examples](https://cloud.google.com/storage/docs/cors-configurations)
For other providers, configure the same origins, methods, and headers using the provider's bucket or storage-account settings.

<a id="multipart-uploads-from-browsers"></a>

### Browser uploads

For uploads from a browser, give the uploading application's origin its own CORS rule, as in the [S3 example](#what-to-configure).

- Allow `PUT` in `AllowedMethods`.
- Include the signed request headers in `AllowedHeaders`, including `If-None-Match` for single-request uploads.
- Include `ETag` in `ExposeHeaders` so the uploader can read each part's receipt and complete a multipart upload.

### Verifying

A preflight probe needs no AWS credentials:

```sh
curl -i -X OPTIONS "https://<bucket>.s3.<region>.amazonaws.com/any-key" \
  -H "Origin: https://example.cloud.rerun.io" \
  -H "Access-Control-Request-Method: GET" \
  -H "Access-Control-Request-Headers: range,if-match"
```

A `200` that echoes the origin in `Access-Control-Allow-Origin` and permits the requested method and headers confirms the preflight succeeded.
A `403` with `CORSResponse: CORS is not enabled for this bucket` means the configuration is missing.

## Upload recordings

### Upload to your bucket, then register

The common workflow is to upload RRDs to your bucket with your existing storage tools, then register their URLs with Rerun DB.
If your recordings are already in a connected bucket, you can go straight to [batch registration](../manage/register-recordings.md#register-a-batch-and-retry-failures).

Your ingestion workers need write access to the bucket and can upload independently of Rerun DB.
Rerun DB needs only read access to index the recordings in place when you register them.
For large files, your uploader can send several parts of a recording in parallel to make better use of the available bandwidth. [S3 multipart uploads](https://docs.aws.amazon.com/AmazonS3/latest/userguide/mpuoverview.html)

If your uploader runs in a browser, [configure CORS for its origin](#browser-uploads).

### Upload a local RRD with the SDK

With Rerun Python SDK 0.45 or later, `dataset.write_segments()` uploads a local RRD to your bucket and registers it as a segment in one call.
See [Write data to a dataset](../manage/write-data.md) for chunk sources, layers, assets, and blueprints.

Your client needs only [Rerun DB write access](users-and-access.md) and a network connection to the bucket.
It makes a round trip to Rerun DB to authorize each file, then sends the recording bytes directly to S3.
For multipart uploads, SDK versions 0.44 and 0.45 send the parts of each file in sequence.

Ask Rerun to enable uploads to a prefix in your S3 bucket, such as `s3://my-bucket/incoming/`.
Grant your deployment's AWS role [read access](#grant-access-to-an-aws-role) and permission to write objects and manage multipart uploads under that prefix.
For an S3-compatible store, grant the same permissions to its access key.
If you encrypt the destination with a customer-managed KMS key, grant the role `kms:GenerateDataKey` and `kms:Decrypt` on that key. [S3 permissions for encrypted multipart uploads](https://docs.aws.amazon.com/AmazonS3/latest/API/API_CreateMultipartUpload.html)

Connect to your deployment's API URL (for example, `rerun://api.example.cloud.rerun.io`) and open the destination dataset by name.
To start a new dataset, use `client.create_dataset(dataset_name)`.

snippet: howto/get_data_out[open_upload_dataset]

With Python SDK 0.45 or later, pass the path to your local RRD to `write_segments()`.
Keep the file unchanged until `wait()` returns.

snippet: howto/get_data_out[write_local_rrd]

With Python SDK 0.44, pass the local RRD path and a new object key to the experimental `client.stage()` method.
The key is the destination path relative to your upload prefix.
Register the storage URL that `stage()` returns.

snippet: howto/get_data_out[stage_recording]

If registration fails, correct the error and retry registration with the same URL.

### Incomplete multipart uploads

The SDK tries to abort a failed or canceled multipart upload.
If the client stops before it can finish, S3 continues to charge for the parts it has stored.
Add a lifecycle rule so S3 cleans up incomplete uploads under your upload prefix. [S3 lifecycle rules for incomplete uploads](https://docs.aws.amazon.com/AmazonS3/latest/userguide/mpu-abort-incomplete-mpu-lifecycle-config.html)

Replace `incoming/` with your prefix and set `DaysAfterInitiation` longer than your longest expected upload.

```json
{
  "Rules": [
    {
      "ID": "abort-incomplete-rerun-uploads",
      "Status": "Enabled",
      "Filter": { "Prefix": "incoming/" },
      "AbortIncompleteMultipartUpload": { "DaysAfterInitiation": 2 }
    }
  ]
}
```

This command replaces the bucket's whole lifecycle configuration.
Save the new rule alongside any existing rules in `lifecycle.json` before applying it.

```sh
aws s3api put-bucket-lifecycle-configuration \
  --bucket my-bucket \
  --lifecycle-configuration file://lifecycle.json
```

If you use Google Cloud Storage’s XML API for multipart uploads, configure a lifecycle rule to remove abandoned parts under your upload prefix. [Google Cloud Storage lifecycle rules for incomplete uploads](https://docs.cloud.google.com/storage/docs/lifecycle#abort-mpu)
