# Multi-arch (amd64, arm64, arm/v7, arm/v6) minimal flasher container for ESP8266, ESP32, and AVR.
# Uses prebuilt Alpine packages for native crypto/serial extensions so esptool installs with zero compilation.
FROM docker.io/library/alpine:3.21

ARG ESPTOOL_VERSION=4.8.1

RUN apk add --no-cache \
        avrdude \
        picocom \
        python3 \
        py3-bitstring \
        py3-cryptography \
        py3-ecdsa \
        py3-intelhex \
        py3-pip \
        py3-pyserial \
        py3-reedsolo \
        py3-setuptools \
        py3-wheel \
        py3-yaml \
    && pip install --break-system-packages --no-cache-dir --no-deps --no-build-isolation "esptool==${ESPTOOL_VERSION}" \
    && apk del --no-cache py3-pip py3-setuptools py3-wheel

WORKDIR /firmware
ENTRYPOINT ["/bin/sh", "-c"]
CMD ["esptool.py version && avrdude -? 2>&1 | tail -n 1"]
