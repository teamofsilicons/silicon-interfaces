# The test programs and the stand-in, with the server's source beside them to read its routes.
# Built from the top folder: docker build -f deploy/pods/test/Dockerfile .
FROM node:24-alpine
RUN apk add --no-cache openssl
WORKDIR /test
COPY crates/server/src /source
COPY deploy/pods/test /test
