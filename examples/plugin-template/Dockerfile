FROM node:24-alpine
WORKDIR /app
COPY --chown=node:node server.mjs .
ARG PLUGIN_VERSION=1.0.0
ENV HOST=0.0.0.0 PORT=8787 PLUGIN_VERSION=${PLUGIN_VERSION}
USER node
EXPOSE 8787
CMD ["node", "server.mjs"]
