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
"""Tests for Sniffer argument validation."""

import pytest

from cflib2._rust import Sniffer


class TestSnifferValidation:
    """Test argument validation in Sniffer.open()

    Validation happens before the Crazyradio is opened, so these tests do not
    need any hardware.
    """

    @pytest.mark.asyncio
    async def test_open_channel_out_of_range(self) -> None:
        """open() should reject channels above 125"""
        with pytest.raises(ValueError, match="Invalid channel 126"):
            await Sniffer.open(channel=126)

    @pytest.mark.asyncio
    async def test_open_invalid_datarate(self) -> None:
        """open() should reject unknown datarates"""
        with pytest.raises(ValueError, match="Invalid datarate '3M'"):
            await Sniffer.open(datarate="3M")

    @pytest.mark.asyncio
    async def test_open_250k_not_supported(self) -> None:
        """open() should reject 250K, which Crazyradio 2.0 does not support"""
        with pytest.raises(ValueError, match="250K is not supported"):
            await Sniffer.open(datarate="250K")

    @pytest.mark.asyncio
    async def test_open_address_wrong_length(self) -> None:
        """open() should reject addresses that are not 5 bytes"""
        with pytest.raises(ValueError, match="address must be exactly 5 bytes"):
            await Sniffer.open(address=[0xE7, 0xE7, 0xE7, 0xE7])

    @pytest.mark.asyncio
    async def test_open_address2_wrong_length(self) -> None:
        """open() should reject a second address that is not 5 bytes"""
        with pytest.raises(ValueError, match="address2 must be exactly 5 bytes"):
            await Sniffer.open(address2=[0xE7] * 6)
