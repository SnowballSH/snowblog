FROM docker.io/library/rust:1.100-bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85 AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p snowblog

FROM docker.io/library/debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
ARG SOURCE_COMMIT=unknown
LABEL org.opencontainers.image.source="https://github.com/SnowballSH/snowblog"
LABEL org.opencontainers.image.revision="${SOURCE_COMMIT}"
LABEL org.opencontainers.image.description="Typst blog service"

RUN groupadd --gid 10001 snowblog \
    && useradd --uid 10001 --gid 10001 --create-home --shell /usr/sbin/nologin snowblog \
    && install -d -o snowblog -g snowblog /data

COPY --from=build /src/target/release/snowblog /usr/local/bin/snowblog
COPY vendor/packages /srv/snowblog/vendor/packages

USER snowblog
ENV SNOWBLOG_LISTEN=0.0.0.0:8080 \
    SNOWBLOG_DATABASE=/data/blog.db \
    SNOWBLOG_PACKAGE_ROOT=/srv/snowblog/vendor/packages

EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/snowblog"]
CMD ["serve"]
