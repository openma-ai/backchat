FROM node:22-alpine
WORKDIR /app
COPY packages/shared/src/controlHub.ts ./packages/shared/src/controlHub.ts
COPY packages/shared/package.json ./packages/shared/package.json
COPY infra/backchat-hub ./infra/backchat-hub
WORKDIR /app/infra/backchat-hub
ENV HUB_HOST=0.0.0.0
ENV HUB_PORT=8787
EXPOSE 8787
CMD ["node", "src/nodeServer.ts"]
