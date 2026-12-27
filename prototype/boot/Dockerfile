FROM debian:trixie-slim
RUN dpkg --add-architecture amd64 && apt-get update -qq && apt-get install -y -qq --no-install-recommends qemu-system-x86 qemu-utils ovmf mtools dosfstools gdisk e2fsprogs fdisk grub-common util-linux && apt-get download grub-efi-amd64-bin:amd64 && dpkg-deb -x grub-efi-amd64-bin*.deb / && rm -f *.deb
