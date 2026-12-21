# syntax=docker/dockerfile:1
# El mismo Debian que la imagen final: compilado en uno más nuevo, el binario podría no arrancar allí
FROM rust:1-slim-bookworm AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY static ./static
RUN cargo build --release --locked && mkdir /data

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /app/target/release/reporadar95 /reporadar95
# Carpeta para el historial (REPORADAR_DB=/data/historial.db); monta aquí un volumen para conservarlo
COPY --from=build --chown=nonroot:nonroot /data /data
ENV REPORADAR_ADDR=0.0.0.0:7095
EXPOSE 7095
ENTRYPOINT ["/reporadar95"]
