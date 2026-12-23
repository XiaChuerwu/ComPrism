use std::borrow::Cow;

/// RFC 854 Telnet command bytes.
pub const IAC: u8 = 255;
pub const DONT: u8 = 254;
pub const DO: u8 = 253;
pub const WONT: u8 = 252;
pub const WILL: u8 = 251;
pub const SB: u8 = 250;
pub const GA: u8 = 249;
pub const EL: u8 = 248;
pub const EC: u8 = 247;
pub const AYT: u8 = 246;
pub const AO: u8 = 245;
pub const IP: u8 = 244;
pub const BRK: u8 = 243;
pub const DM: u8 = 242;
pub const NOP: u8 = 241;
pub const SE: u8 = 240;

/// RFC 854 / RFC 856 / RFC 857 / RFC 858 Telnet option codes.
pub const OPT_BINARY: u8 = 0;
pub const OPT_ECHO: u8 = 1;
pub const OPT_SGA: u8 = 3;

/// Per-connection protocol mode.
///
/// Connections always start in [`ProtocolMode::RawTcp`] and **never** emit
/// unsolicited IAC bytes on connect. Switching to [`ProtocolMode::Telnet`]
/// occurs lazily only when the client sends `0xFF` (`IAC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProtocolMode {
    #[default]
    RawTcp,
    Telnet,
}

/// Output produced by [`TelnetIacFilter::process_client_to_serial`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilterOutput {
    /// Clean payload bytes ready to forward to the serial port (0 IAC leakage).
    pub data: Vec<u8>,
    /// Minimal RFC 854 negotiation replies to send back to this TCP client only.
    pub telnet_replies: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserState {
    Data,
    Iac,
    Negotiate(u8),
    Subneg,
    SubnegIac,
}

const OPT_BIT_BINARY: u8 = 1 << 0;
const OPT_BIT_ECHO: u8 = 1 << 1;
const OPT_BIT_SGA: u8 = 1 << 2;

/// Byte-by-byte RFC 854 Telnet IAC filter supporting arbitrary TCP packet
/// fragmentation and coalescing with zero unbounded buffering.
///
/// Uses compact RFC 1143 option bitmasks to prevent duplicate-negotiation reply
/// storms from non-compliant peers.
#[derive(Debug, Clone)]
pub struct TelnetIacFilter {
    mode: ProtocolMode,
    state: ParserState,
    suppress_next_nul: bool,
    local_enabled: u8,
    remote_enabled: u8,
}

impl Default for TelnetIacFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl TelnetIacFilter {
    /// Creates a new filter starting in [`ProtocolMode::RawTcp`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            mode: ProtocolMode::RawTcp,
            state: ParserState::Data,
            suppress_next_nul: false,
            local_enabled: 0,
            remote_enabled: 0,
        }
    }

    /// Returns the currently detected protocol mode for this client.
    #[must_use]
    pub const fn mode(&self) -> ProtocolMode {
        self.mode
    }

    /// Filters a chunk received from a TCP client, stripping Telnet IAC commands
    /// and generating minimal negotiation replies when operating in Telnet mode.
    pub fn process_client_to_serial(&mut self, input: &[u8]) -> FilterOutput {
        // Zero-overhead fast path for pure Raw TCP traffic.
        if self.mode == ProtocolMode::RawTcp
            && self.state == ParserState::Data
            && !input.contains(&IAC)
        {
            return FilterOutput {
                data: input.to_vec(),
                telnet_replies: Vec::new(),
            };
        }

        let mut out = FilterOutput {
            data: Vec::with_capacity(input.len()),
            telnet_replies: Vec::new(),
        };

        for &byte in input {
            match self.state {
                ParserState::Data => {
                    if byte == IAC {
                        self.mode = ProtocolMode::Telnet;
                        self.state = ParserState::Iac;
                    } else {
                        self.emit_data_byte(byte, &mut out.data);
                    }
                }
                ParserState::Iac => match byte {
                    IAC => {
                        // Escaped literal 0xFF data byte.
                        self.state = ParserState::Data;
                        self.emit_data_byte(IAC, &mut out.data);
                    }
                    WILL | WONT | DO | DONT => {
                        self.state = ParserState::Negotiate(byte);
                    }
                    SB => {
                        self.state = ParserState::Subneg;
                    }
                    _ => {
                        // 2-byte Telnet commands (NOP, BRK, AYT, GA, DM, IP, AO, EC, EL, etc.)
                        self.state = ParserState::Data;
                    }
                },
                ParserState::Negotiate(cmd) => {
                    self.state = ParserState::Data;
                    self.handle_negotiation(cmd, byte, &mut out.telnet_replies);
                }
                ParserState::Subneg => {
                    if byte == IAC {
                        self.state = ParserState::SubnegIac;
                    }
                }
                ParserState::SubnegIac => {
                    if byte == SE {
                        self.state = ParserState::Data;
                    } else if byte == IAC {
                        // Escaped 0xFF inside subnegotiation; remain inside SB.
                        self.state = ParserState::Subneg;
                    } else {
                        // Non-SE command inside SB; stay in subnegotiation until IAC SE.
                        self.state = ParserState::Subneg;
                    }
                }
            }
        }

        out
    }

    /// Encodes serial RX bytes for transmission to this client.
    ///
    /// Returns a zero-copy borrow in [`ProtocolMode::RawTcp`] (and in
    /// [`ProtocolMode::Telnet`] whenever the slice contains no `0xFF`).
    /// In [`ProtocolMode::Telnet`], every literal `0xFF` byte is escaped as
    /// `0xFF 0xFF`.
    #[must_use]
    pub fn encode_serial_to_client<'a>(&self, data: &'a [u8]) -> Cow<'a, [u8]> {
        if self.mode == ProtocolMode::RawTcp || !data.contains(&IAC) {
            return Cow::Borrowed(data);
        }

        let extra = data.iter().filter(|&&b| b == IAC).count();
        let mut escaped = Vec::with_capacity(data.len() + extra);
        for &b in data {
            escaped.push(b);
            if b == IAC {
                escaped.push(IAC);
            }
        }
        Cow::Owned(escaped)
    }

    fn emit_data_byte(&mut self, byte: u8, out: &mut Vec<u8>) {
        if self.mode == ProtocolMode::Telnet {
            if self.suppress_next_nul {
                self.suppress_next_nul = false;
                if byte == b'\0' {
                    return;
                }
            }
            if byte == b'\r' {
                self.suppress_next_nul = true;
            }
        }
        out.push(byte);
    }
    fn handle_negotiation(&mut self, cmd: u8, opt: u8, replies: &mut Vec<u8>) {
        match cmd {
            DO => match local_option_bit(opt) {
                Some(bit) => {
                    if (self.local_enabled & bit) == 0 {
                        self.local_enabled |= bit;
                        replies.extend_from_slice(&[IAC, WILL, opt]);
                    }
                }
                None => {
                    replies.extend_from_slice(&[IAC, WONT, opt]);
                }
            },
            WILL => match remote_option_bit(opt) {
                Some(bit) => {
                    if (self.remote_enabled & bit) == 0 {
                        self.remote_enabled |= bit;
                        replies.extend_from_slice(&[IAC, DO, opt]);
                    }
                }
                None => {
                    replies.extend_from_slice(&[IAC, DONT, opt]);
                }
            },
            // Absorb DONT / WONT silently to prevent RFC 854 negotiation loops,
            // while clearing enabled state so future valid re-negotiation works.
            DONT => {
                if let Some(bit) = local_option_bit(opt) {
                    self.local_enabled &= !bit;
                }
            }
            WONT => {
                if let Some(bit) = remote_option_bit(opt) {
                    self.remote_enabled &= !bit;
                }
            }
            _ => {}
        }
    }
}

const fn local_option_bit(opt: u8) -> Option<u8> {
    match opt {
        OPT_BINARY => Some(OPT_BIT_BINARY),
        OPT_ECHO => Some(OPT_BIT_ECHO),
        OPT_SGA => Some(OPT_BIT_SGA),
        _ => None,
    }
}

const fn remote_option_bit(opt: u8) -> Option<u8> {
    match opt {
        OPT_BINARY => Some(OPT_BIT_BINARY),
        OPT_SGA => Some(OPT_BIT_SGA),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_tcp_mode_has_no_unsolicited_iac_and_passes_cr_nul_and_ff_untouched() {
        let mut filter = TelnetIacFilter::new();
        assert_eq!(filter.mode(), ProtocolMode::RawTcp);

        let out = filter.process_client_to_serial(b"ls -la\r\0");
        assert_eq!(filter.mode(), ProtocolMode::RawTcp);
        assert_eq!(out.data, b"ls -la\r\0");
        assert!(out.telnet_replies.is_empty());

        // Downlink in RawTcp mode is zero-copy even when 0xFF is present.
        let downlink_src = [0x01, IAC, 0x02];
        let encoded = filter.encode_serial_to_client(&downlink_src);
        assert!(matches!(encoded, Cow::Borrowed(_)));
        assert_eq!(encoded.as_ref(), &downlink_src);
    }

    #[test]
    fn handles_one_byte_fragmentation_across_negotiation_subneg_and_text() {
        let mut filter = TelnetIacFilter::new();
        let stream: Vec<u8> = vec![
            // IAC DO SGA -> IAC WILL SGA
            IAC, DO, OPT_SGA, // IAC DO ECHO -> IAC WILL ECHO
            IAC, DO, OPT_ECHO, // IAC WILL NAWS(31) -> IAC DONT 31
            IAC, WILL, 31, // IAC SB 31 ... IAC IAC ... IAC SE (swallowed completely)
            IAC, SB, 31, 0, 80, IAC, IAC, SE, 0, 24, IAC, SE, // 2-byte command IAC NOP
            IAC, NOP, // Normal payload + escaped 0xFF
            b'h', b'i', IAC, IAC, b'!',
        ];

        let mut all_data = Vec::new();
        let mut all_replies = Vec::new();
        for &byte in &stream {
            let out = filter.process_client_to_serial(&[byte]);
            all_data.extend_from_slice(&out.data);
            all_replies.extend_from_slice(&out.telnet_replies);
        }

        assert_eq!(filter.mode(), ProtocolMode::Telnet);
        assert_eq!(all_data, vec![b'h', b'i', IAC, b'!']);
        assert_eq!(
            all_replies,
            vec![
                IAC, WILL, OPT_SGA, //
                IAC, WILL, OPT_ECHO, //
                IAC, DONT, 31,
            ]
        );
    }

    #[test]
    fn handles_coalesced_multi_commands_and_option_negotiation_matrix() {
        let mut filter = TelnetIacFilter::new();
        let coalesced = vec![
            b'A', IAC, DO, OPT_BINARY, // -> WILL BINARY
            IAC, WILL, OPT_SGA, // -> DO SGA
            IAC, WILL, OPT_BINARY, // -> DO BINARY
            IAC, DO, 34, // unknown DO -> WONT 34
            IAC, WILL, 24, // unknown WILL -> DONT 24
            IAC, WONT, 24, // absorb silently (no loop)
            IAC, DONT, 34, // absorb silently (no loop)
            IAC, BRK, // 2-byte command absorbed
            b'B', IAC, IAC, b'C',
        ];

        let out = filter.process_client_to_serial(&coalesced);
        assert_eq!(out.data, vec![b'A', b'B', IAC, b'C']);
        assert_eq!(
            out.telnet_replies,
            vec![
                IAC, WILL, OPT_BINARY, //
                IAC, DO, OPT_SGA, //
                IAC, DO, OPT_BINARY, //
                IAC, WONT, 34, //
                IAC, DONT, 24,
            ]
        );
    }

    #[test]
    fn normalizes_split_cr_nul_in_telnet_mode_with_zero_enter_latency() {
        let mut filter = TelnetIacFilter::new();
        // Activate Telnet mode via IAC DO SGA
        let init = filter.process_client_to_serial(&[IAC, DO, OPT_SGA]);
        assert_eq!(init.telnet_replies, vec![IAC, WILL, OPT_SGA]);
        assert!(init.data.is_empty());

        // Packet 1: '\r' must be emitted immediately (zero Enter latency!)
        let p1 = filter.process_client_to_serial(b"dmesg\r");
        assert_eq!(p1.data, b"dmesg\r");

        // Packet 2: trailing '\0' from Telnet NVT CR-NUL is dropped
        let p2 = filter.process_client_to_serial(b"\0");
        assert!(p2.data.is_empty());

        // Only a single immediately following NUL is dropped; second NUL passes through
        let p3 = filter.process_client_to_serial(b"\r\0\0");
        assert_eq!(p3.data, b"\r\0");

        // CR-LF is preserved intact
        let p4 = filter.process_client_to_serial(b"ok\r\n");
        assert_eq!(p4.data, b"ok\r\n");
    }

    #[test]
    fn encodes_downlink_ff_only_in_telnet_mode() {
        let mut filter = TelnetIacFilter::new();
        let _ = filter.process_client_to_serial(&[IAC, NOP]);
        assert_eq!(filter.mode(), ProtocolMode::Telnet);

        // No 0xFF -> zero-copy borrow
        let clean = b"hello world\r\n";
        let enc_clean = filter.encode_serial_to_client(clean);
        assert!(matches!(enc_clean, Cow::Borrowed(_)));
        assert_eq!(enc_clean.as_ref(), clean);

        // Contains 0xFF -> escaped as 0xFF 0xFF
        let binary = [0x10, IAC, 0x20, IAC, IAC];
        let enc_bin = filter.encode_serial_to_client(&binary);
        assert!(matches!(enc_bin, Cow::Owned(_)));
        assert_eq!(
            enc_bin.as_ref(),
            &[0x10, IAC, IAC, 0x20, IAC, IAC, IAC, IAC]
        );
    }

    #[test]
    fn suppresses_duplicate_negotiation_replies_per_rfc1143() {
        let mut filter = TelnetIacFilter::new();

        // Repeated IAC DO SGA must produce only one IAC WILL SGA reply
        let out = filter.process_client_to_serial(&[
            IAC, DO, OPT_SGA, //
            IAC, DO, OPT_SGA, //
            IAC, DO, OPT_SGA,
        ]);
        assert_eq!(out.telnet_replies, vec![IAC, WILL, OPT_SGA]);
        assert!(out.data.is_empty());

        // Another subsequent IAC DO SGA still produces zero duplicate replies
        let dup = filter.process_client_to_serial(&[IAC, DO, OPT_SGA]);
        assert!(dup.telnet_replies.is_empty());

        // Repeated IAC WILL BINARY produces only one IAC DO BINARY reply
        let will_dup = filter.process_client_to_serial(&[
            IAC, WILL, OPT_BINARY, //
            IAC, WILL, OPT_BINARY,
        ]);
        assert_eq!(will_dup.telnet_replies, vec![IAC, DO, OPT_BINARY]);

        // After IAC DONT SGA disables the option, a later IAC DO SGA replies once again
        let disable = filter.process_client_to_serial(&[IAC, DONT, OPT_SGA]);
        assert!(disable.telnet_replies.is_empty());
        let reenable = filter.process_client_to_serial(&[IAC, DO, OPT_SGA, IAC, DO, OPT_SGA]);
        assert_eq!(reenable.telnet_replies, vec![IAC, WILL, OPT_SGA]);
    }
}
