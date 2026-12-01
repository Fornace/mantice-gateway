# Echo Plugin

A zero-dependency Node.js plugin that echoes the last user message in Chat Completions, Responses and Messages, buffered or streamed.

## Run locally

Start your local Mantice gateway with `MANTICE_ALLOW_LOCAL_PLUGIN_REPOS=1` so it can fetch the example from loopback. Leave this setting off on public gateways. From this directory, with Node.js 24+:

```sh
node scripts/build-repo.mjs
node server.mjs
```

Open `http://127.0.0.1:8787`, then choose **Add to Mantice**. Install Echo Plugin, add an Echo Plugin provider and choose **Sign in** with the local demo code `demo`. Add the discovered `echo-v1` model to routing. For an existing gateway URL, pass `--gateway` to the build command.

## Publish

Copy this directory, including `.github`, to the root of your plugin repository. Set GitHub Pages build source to **GitHub Actions**. Set the optional `MANTICE_URL` repository variable for the add link. Push to `main` for an OCI image, four native archives and the Pages listing. Make the package and release downloads public if distributing them to others.

For deployment, set `MANTICE_PLUGIN_SECRET` and your own `MANTICE_TEMPLATE_CODE`. Add the deployed HTTPS endpoint using **Connect Server**. See [the Mantice plugin specification](https://github.com/Fornace/mantice-gateway/blob/main/docs/PLUGINS.md).
