# The telemetry server the agents use: `zf mcp-serve`, with the flight library mounted read-only.
# The aiSlang runtime starts it as:
#     docker run -i --rm -v <library>:/data:ro zipflight.local/zf-mcp:local /data
#
# The image carries the `zf` you built on this machine (build-image.sh copies it next to this
# file), so the base must be this machine's distribution: the program needs its C and C++
# libraries and nothing else. build-image.sh picks it from /etc/os-release.
ARG BASE_IMAGE=ubuntu:24.04
FROM ${BASE_IMAGE}
COPY zf /usr/local/bin/zf
# No network, no shell work, no writes: the server reads Parquet files under /data and answers
# on standard output. It runs as the user who built the image (build-image.sh passes the ids),
# so that it can read that user's library.
ARG RUN_AS=65534:65534
USER ${RUN_AS}
ENTRYPOINT ["/usr/local/bin/zf", "mcp-serve"]
CMD ["/data"]
