# Packages prebuilt server, CLI, and web artifacts from target/ (built by scripts/build).

FROM buildpack-deps:trixie-curl AS model
COPY scripts/model /get-model
RUN mkdir /model && /get-model /model

# Debian with curl, for the health check.
FROM buildpack-deps:trixie-curl
LABEL org.opencontainers.image.source=https://github.com/CalebFenton/topos
COPY --from=model /model /model
COPY target/dx/topos-web/release/web/public /web
COPY target/release/topos-server target/release/toposctl /usr/local/bin/
# A new Docker volume takes the owner of this directory, so the server can write uploaded files.
RUN install --directory --owner nobody --group nogroup /files
# The pinned ONNX Runtime does not report to Microsoft. The last one keeps a later version from it.
# TOPOS_URL is for `toposctl` in this container; it needs TOPOS_TOKEN beside it.
ENV TOPOS_LISTEN=0.0.0.0:7310 TOPOS_WEB_DIR=/web TOPOS_MODEL_DIR=/model TOPOS_FILES_DIR=/files ORT_DISABLE_TELEMETRY=1 \
    TOPOS_URL=http://127.0.0.1:7310
# The base image has this user; the rule is for hosts that must resolve the name.
# hadolint ignore=DL3066
USER nobody
# Fail at build time if the host glibc used to link topos-server is newer than this base image.
RUN ["topos-server", "--help"]
ENTRYPOINT ["topos-server"]
CMD ["serve"]
