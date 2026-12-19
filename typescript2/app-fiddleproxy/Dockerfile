FROM node:24-slim

WORKDIR /usr/src/app

COPY package.json ./
RUN npm install --prod

COPY . .

USER node

CMD [ "node", "server.js" ]
