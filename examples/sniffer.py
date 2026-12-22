# ,---------,       ____  _ __
# |  ,-^-,  |      / __ )(_) /_______________ _____  ___
# | (  O  ) |     / __  / / __/ ___/ ___/ __ `/_  / / _ \
# | / ,--'  |    / /_/ / / /_/ /__/ /  / /_/ / / /_/  __/
#    +------`   /_____/_/\__/\___/_/   \__,_/ /___/\___/
#
# Copyright (C) 2026 Bitcraze AB
#
# This program is free software: you can redistribute it and/or modify
# it under the terms of the GNU General Public License as published by
# the Free Software Foundation, either version 3 of the License, or
# (at your option) any later version.
#
# This program is distributed in the hope that it will be useful,
# but WITHOUT ANY WARRANTY; without even the implied warranty of
# MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
# GNU General Public License for more details.
#
# You should have received a copy of the GNU General Public License
# along with this program. If not, see <http://www.gnu.org/licenses/>.
"""
Sniff Crazyflie radio traffic with a Crazyradio 2.0.

Prints every packet seen on the given channel, datarate and address. That
includes both directions of a link: the commands sent to the Crazyflie and
the acknowledgements it sends back. To watch a live link, run this with a
second Crazyradio, since the sniffer needs the dongle to itself.

Payloads are decoded as CRTP by default. Use --raw for traffic that is not
CRTP, such as broadcasts from your own firmware: the payload is then printed
as plain hex.

Requires a Crazyradio 2.0 with firmware 5.4 or later.

Example usage:
    python sniffer.py                                # Channel 80, 2M, E7E7E7E7E7
    python sniffer.py --channel 60 --datarate 1M     # Other channel and datarate
    python sniffer.py --address E7E7E7E701 --address2 E7E7E7E702
    python sniffer.py --radio 1 --skip-null          # Second dongle, hide null packets
    python sniffer.py --raw --address E7E7E7E7FF     # Raw broadcast payloads
    python sniffer.py --duration 10                  # Stop after 10 seconds
"""

import asyncio
import contextlib
from dataclasses import dataclass

import tyro

from cflib2 import Sniffer
from cflib2.sniffer import SnifferPacket


@dataclass
class Args:
    radio: int = 0
    """Index of the Crazyradio to sniff with"""
    channel: int = 80
    """Radio channel (0-125)"""
    datarate: str = "2M"
    """Datarate: 250K, 1M or 2M"""
    address: str = "E7E7E7E7E7"
    """Address to listen on (5 bytes in hex)"""
    address2: str | None = None
    """Optional second address to listen on (5 bytes in hex)"""
    raw: bool = False
    """Print payloads as plain hex instead of decoding a CRTP header"""
    skip_null: bool = False
    """Hide empty packets, and CRTP null packets (link keep-alives) unless --raw"""
    duration: float | None = None
    """Stop after this many seconds (default: run until Ctrl-C)"""


def parse_address(address: str) -> list[int]:
    if len(address) != 10:
        raise ValueError(
            f"Address must be exactly 10 hex characters (5 bytes): {address}"
        )
    return list(bytes.fromhex(address))


def is_null(payload: bytes, raw: bool) -> bool:
    if len(payload) == 0:
        return True
    # CRTP port 15 channel 3 is the null packet used to poll for downlink data
    return not raw and (payload[0] & 0xF3) == 0xF3


def describe(payload: bytes, raw: bool) -> str:
    if not payload:
        return "(empty)"
    if raw:
        return payload.hex(" ")
    header = payload[0]
    port = header >> 4
    channel = header & 0x03
    return f"crtp {port:2d}:{channel} {payload[1:].hex(' ')}"


async def main() -> None:
    args = tyro.cli(Args)

    sniffer = await Sniffer.open(
        radio_nth=args.radio,
        channel=args.channel,
        datarate=args.datarate,
        address=parse_address(args.address),
        address2=parse_address(args.address2) if args.address2 else None,
    )
    addresses = args.address + (f" + {args.address2}" if args.address2 else "")
    print(
        f"Sniffing channel {args.channel} at {args.datarate} on {addresses}. Ctrl-C to stop."
    )

    count = 0
    first_ts: int | None = None
    try:
        timeout = (
            asyncio.timeout(args.duration)
            if args.duration
            else contextlib.nullcontext()
        )
        async with timeout:
            packet: SnifferPacket
            async for packet in sniffer:
                count += 1
                payload = packet.payload
                if args.skip_null and is_null(payload, args.raw):
                    continue
                if first_ts is None:
                    first_ts = packet.timestamp_us
                t_ms = ((packet.timestamp_us - first_ts) & 0xFFFFFFFF) / 1000
                print(
                    f"{t_ms:10.3f} ms  pipe {packet.pipe}  {packet.rssi_dbm:4d} dBm  "
                    f"len {len(payload):2d}  {describe(payload, args.raw)}"
                )
    except TimeoutError:
        pass
    finally:
        dropped = await sniffer.drop_count()
        await sniffer.close()
        print(f"\n{count} packets received, {dropped} dropped by the dongle")


if __name__ == "__main__":
    with contextlib.suppress(KeyboardInterrupt):
        asyncio.run(main())
