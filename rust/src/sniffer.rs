// ,---------,       ____  _ __
// |  ,-^-,  |      / __ )(_) /_______________ _____  ___
// | (  O  ) |     / __  / / __/ ___/ ___/ __ `/_  / / _ \
// | / ,--'  |    / /_/ / / /_/ /__/ /  / /_/ / / /_/  __/
//    +------`   /_____/_/\__/\___/_/   \__,_/ /___/\___/
//
// Copyright (C) 2026 Bitcraze AB
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program. If not, see <http://www.gnu.org/licenses/>.

//! Crazyradio 2.0 sniffer mode

use crazyflie_lib::crazyflie_link::crazyradio::{
    self, Channel, Crazyradio, Datarate, ReceivedSnifferPacket, SnifferReceiver, SnifferSender,
};
use pyo3::exceptions::{PyStopAsyncIteration, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use pyo3_stub_gen_derive::*;
use std::sync::Arc;
use tokio::sync::{watch, Mutex};

use crate::error::LinkError;

fn radio_err(context: &str, err: crazyradio::Error) -> PyErr {
    LinkError::new_err(format!("{context}: {err}"))
}

fn closed_err() -> PyErr {
    LinkError::new_err("Sniffer is closed")
}

fn parse_address(name: &str, address: &[u8]) -> PyResult<[u8; 5]> {
    address
        .try_into()
        .map_err(|_| PyValueError::new_err(format!("{name} must be exactly 5 bytes")))
}

fn parse_datarate(datarate: &str) -> PyResult<Datarate> {
    match datarate.to_ascii_uppercase().as_str() {
        "1M" => Ok(Datarate::Dr1M),
        "2M" => Ok(Datarate::Dr2M),
        // Crazyradio 2.0 has no 250K mode: the firmware keeps the current
        // datarate, so the sniffer would silently capture at 1M or 2M.
        "250K" => Err(PyValueError::new_err(
            "Datarate 250K is not supported by Crazyradio 2.0: must be '1M' or '2M'",
        )),
        _ => Err(PyValueError::new_err(format!(
            "Invalid datarate '{datarate}': must be '1M' or '2M'"
        ))),
    }
}

/// A packet captured in sniffer mode
#[gen_stub_pyclass]
#[pyclass(frozen)]
pub struct SnifferPacket {
    rssi_dbm: i16,
    pipe: u8,
    timestamp_us: u32,
    payload: Vec<u8>,
}

impl From<ReceivedSnifferPacket> for SnifferPacket {
    fn from(p: ReceivedSnifferPacket) -> Self {
        SnifferPacket {
            rssi_dbm: p.rssi_dbm,
            pipe: p.pipe,
            timestamp_us: p.timestamp_us,
            payload: p.payload,
        }
    }
}

#[gen_stub_pymethods]
#[pymethods]
impl SnifferPacket {
    /// Received signal strength in dBm (negative, e.g. -60)
    #[getter]
    fn rssi_dbm(&self) -> i16 {
        self.rssi_dbm
    }

    /// Pipe the packet was received on: 0 for `address`, 1 for `address2`
    #[getter]
    fn pipe(&self) -> u8 {
        self.pipe
    }

    /// Radio timestamp in microseconds since sniffing started (wraps every ~71 minutes)
    #[getter]
    fn timestamp_us(&self) -> u32 {
        self.timestamp_us
    }

    /// Raw ESB payload (0 to 63 bytes)
    #[getter]
    fn payload<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, &self.payload)
    }

    fn __repr__(&self) -> String {
        let hex: String = self.payload.iter().map(|b| format!("{b:02x}")).collect();
        format!(
            "SnifferPacket(pipe={}, rssi_dbm={}, timestamp_us={}, payload=bytes.fromhex('{}'))",
            self.pipe, self.rssi_dbm, self.timestamp_us, hex
        )
    }
}

/// Passive packet sniffer using a Crazyradio 2.0
///
/// The radio listens continuously on one channel and datarate and reports
/// every valid ESB packet sent to `address` (pipe 0) or `address2` (pipe 1).
/// Packets in both directions are captured: the PC to Crazyflie packets and
/// the Crazyflie's acknowledgements.
///
/// The sniffer needs exclusive access to the dongle, so it cannot use a
/// radio that a `LinkContext` in the same process is using for a connection.
/// Use a second Crazyradio to sniff an active link. Requires Crazyradio 2.0
/// firmware 5.4 or later, the first with sniffer support.
///
/// Example:
///     sniffer = await Sniffer.open(channel=80, datarate="2M")
///     try:
///         async for packet in sniffer:
///             print(packet.pipe, packet.rssi_dbm, packet.payload.hex())
///     finally:
///         await sniffer.close()
#[gen_stub_pyclass]
#[pyclass]
pub struct Sniffer {
    receiver: Arc<Mutex<Option<SnifferReceiver>>>,
    // Holds a reference to the USB device handle, so it is dropped on close
    // to release the dongle.
    sender: std::sync::Mutex<Option<SnifferSender>>,
    closed: watch::Sender<bool>,
}

impl Sniffer {
    /// Wait for the next packet. `Ok(None)` means the sniffer has been closed.
    async fn recv(
        receiver: Arc<Mutex<Option<SnifferReceiver>>>,
        mut closed: watch::Receiver<bool>,
    ) -> PyResult<Option<SnifferPacket>> {
        let guard = tokio::select! {
            guard = receiver.lock() => guard,
            _ = closed.wait_for(|c| *c) => return Ok(None),
        };
        let Some(rx) = guard.as_ref() else {
            return Ok(None);
        };
        tokio::select! {
            biased;
            _ = closed.wait_for(|c| *c) => Ok(None),
            packet = rx.recv() => match packet {
                Some(Ok(p)) => Ok(Some(p.into())),
                Some(Err(e)) => Err(radio_err("Sniffer receive failed", e)),
                None => Ok(None),
            },
        }
    }

    fn sender(&self) -> PyResult<SnifferSender> {
        self.sender.lock().unwrap().clone().ok_or_else(closed_err)
    }
}

#[gen_stub_pymethods]
#[pymethods]
impl Sniffer {
    /// Open a Crazyradio and start sniffing
    ///
    /// Args:
    ///     radio_nth: Index of the Crazyradio to use (ignored if `serial` is given)
    ///     channel: Radio channel (0-125)
    ///     datarate: "1M" or "2M" (Crazyradio 2.0 does not support 250K)
    ///     address: 5-byte address to listen on (pipe 0)
    ///     address2: Optional second 5-byte address to listen on (pipe 1)
    ///     serial: Open the Crazyradio with this serial number instead of by index
    ///
    /// Returns:
    ///     A running Sniffer. Call `close()` when done to release the dongle.
    #[staticmethod]
    #[pyo3(signature = (radio_nth=0, channel=80, datarate="2M", address=None, address2=None, serial=None))]
    #[gen_stub(override_return_type(type_repr = "collections.abc.Coroutine[typing.Any, typing.Any, Sniffer]"))]
    fn open<'py>(
        py: Python<'py>,
        radio_nth: usize,
        channel: u8,
        datarate: &str,
        address: Option<Vec<u8>>,
        address2: Option<Vec<u8>>,
        serial: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let channel = Channel::from_number(channel).map_err(|_| {
            PyValueError::new_err(format!("Invalid channel {channel}: must be 0-125"))
        })?;
        let datarate = parse_datarate(datarate)?;
        let address = match address {
            Some(a) => parse_address("address", &a)?,
            None => [0xE7; 5],
        };
        // Pipe 1 is always enabled in sniffer mode and keeps whatever address
        // it was last given, so mirror pipe 0 when no second address is wanted.
        let address2 = match address2 {
            Some(a) => parse_address("address2", &a)?,
            None => address,
        };

        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let mut cr = match serial {
                Some(s) => Crazyradio::open_by_serial_async(&s).await,
                None => Crazyradio::open_nth_async(radio_nth).await,
            }
            .map_err(|e| radio_err("Failed to open Crazyradio", e))?;

            cr.set_channel(channel)
                .and_then(|_| cr.set_datarate(datarate))
                .and_then(|_| cr.set_address(&address))
                .and_then(|_| cr.set_sniffer_address(0, &address))
                .and_then(|_| cr.set_sniffer_address(1, &address2))
                .map_err(|e| radio_err("Failed to configure Crazyradio for sniffing (Crazyradio 2.0 with firmware 5.4+ required)", e))?;

            let (receiver, sender) = cr.enter_sniffer_mode_async().await.map_err(|e| {
                radio_err("Failed to enter sniffer mode (Crazyradio 2.0 with firmware 5.4+ required)", e)
            })?;

            Ok(Sniffer {
                receiver: Arc::new(Mutex::new(Some(receiver))),
                sender: std::sync::Mutex::new(Some(sender)),
                closed: watch::Sender::new(false),
            })
        })
    }

    /// Wait for and return the next sniffed packet
    ///
    /// Raises LinkError if the sniffer is closed or the dongle reports an error.
    #[gen_stub(override_return_type(type_repr = "collections.abc.Coroutine[typing.Any, typing.Any, SnifferPacket]"))]
    fn next<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let receiver = self.receiver.clone();
        let closed = self.closed.subscribe();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            Sniffer::recv(receiver, closed).await?.ok_or_else(closed_err)
        })
    }

    fn __aiter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    #[gen_stub(override_return_type(type_repr = "typing.Awaitable[SnifferPacket]"))]
    fn __anext__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let receiver = self.receiver.clone();
        let closed = self.closed.subscribe();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            Sniffer::recv(receiver, closed)
                .await?
                .ok_or_else(|| PyStopAsyncIteration::new_err(()))
        })
    }

    /// Transmit a broadcast (no-ack) packet while sniffing
    ///
    /// Uses the sniffer's channel and datarate. The radio leaves RX for about
    /// 1 ms while transmitting, so packets in that window are missed.
    ///
    /// Args:
    ///     address: 5-byte destination address
    ///     data: Payload, 1 to 63 bytes
    #[gen_stub(override_return_type(type_repr = "collections.abc.Coroutine[typing.Any, typing.Any, None]"))]
    fn send_broadcast<'py>(&self, py: Python<'py>, address: Vec<u8>, data: Vec<u8>) -> PyResult<Bound<'py, PyAny>> {
        let address = parse_address("address", &address)?;
        if data.is_empty() || data.len() > 63 {
            return Err(PyValueError::new_err("data must be 1 to 63 bytes"));
        }
        let sender = self.sender()?;
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            sender
                .send_broadcast(&address, &data)
                .await
                .map_err(|e| radio_err("Sniffer broadcast failed", e))
        })
    }

    /// Number of packets the dongle dropped because the host did not read
    /// them fast enough, counted since sniffing started
    #[gen_stub(override_return_type(type_repr = "collections.abc.Coroutine[typing.Any, typing.Any, builtins.int]"))]
    fn drop_count<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let sender = self.sender()?;
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            sender
                .get_drop_count()
                .await
                .map_err(|e| radio_err("Failed to read sniffer drop count", e))
        })
    }

    /// Stop sniffing and release the Crazyradio
    ///
    /// Any pending `next()` raises LinkError and `async for` loops end.
    /// Calling `close()` more than once is allowed.
    #[gen_stub(override_return_type(type_repr = "collections.abc.Coroutine[typing.Any, typing.Any, None]"))]
    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.closed.send_replace(true);
        self.sender.lock().unwrap().take();
        let receiver = self.receiver.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let taken = receiver.lock().await.take();
            if let Some(rx) = taken {
                // Dropping the returned radio closes the USB device
                rx.close()
                    .await
                    .map_err(|e| radio_err("Failed to exit sniffer mode", e))?;
            }
            Ok(())
        })
    }
}
