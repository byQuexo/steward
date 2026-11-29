---
title: VPN Setup (scan)
owner: it
version: "2025.4"
scanned: true
---
# VPN Setup

Acme uses WireGuard for remote access. The server is vpn.acme.example on port 51820.

1. Install WireGuard from the Software Center.
2. Download the configuration file in the self-service portal under My Access.
3. Import the file into WireGuard and activate the connection.
<!-- page -->
## Troubleshooting

Message handshake did not complete: The system time of the device is off. Synchronize the time and reconnect.

No access to internal pages: Enter the DNS server 10.20.0.53 or restart the device.

If the error persists, open a ticket in the VPN category.
