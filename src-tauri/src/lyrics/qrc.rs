// Copyright 2026 Atemukesu
// SPDX-License-Identifier: GPL-3.0-only

//! QQ Music QRC decryption (word-by-word lyrics).
//!
//! `lyric_download.fcg?lrctype=4` returns a hex payload that QQ encrypts with a
//! deliberately "broken" DES variant applied three times (decrypt → encrypt →
//! decrypt) and then zlib-compresses. A standard DES/3DES implementation cannot
//! decrypt it: two S-boxes contain duplicated entries and the key schedule masks
//! with `0xfffffff0` instead of `0x0fffffff`.
//!
//! The bit-exact algorithm below is ported from the MIT-licensed C++ reference
//! in `qq49371114/lx-music-api-server` (`deps/pyqdes/des.cpp`, itself Brad
//! Conte's public-domain DES). Nothing here is GPL.

// The bit-twiddling below is a faithful 1:1 port of the C reference, so keep
// the redundant masks and index loops exactly as they are.
#![allow(
    clippy::identity_op,
    clippy::needless_range_loop,
    clippy::manual_is_multiple_of
)]

use std::io::Read;

use flate2::read::{DeflateDecoder, ZlibDecoder};

use crate::core::error::AppError;

const KEY1: [u8; 16] = [
    0x21, 0x40, 0x23, 0x29, 0x28, 0x4e, 0x48, 0x4c, 0x69, 0x75, 0x79, 0x2a, 0x24, 0x25, 0x5e, 0x26,
];
const KEY2: [u8; 16] = [
    0x31, 0x32, 0x33, 0x5a, 0x58, 0x43, 0x21, 0x40, 0x23, 0x29, 0x28, 0x2a, 0x24, 0x25, 0x5e, 0x26,
];
const KEY3: [u8; 16] = [
    0x21, 0x40, 0x23, 0x29, 0x28, 0x2a, 0x24, 0x25, 0x5e, 0x26, 0x61, 0x62, 0x63, 0x44, 0x45, 0x46,
];

const SBOX1: [u8; 64] = [
    14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7, 0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12, 11,
    9, 5, 3, 8, 4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0, 15, 12, 8, 2, 4, 9, 1, 7, 5,
    11, 3, 14, 10, 0, 6, 13,
];
// NOTE: row 2 holds two 15s — this corruption is intentional and part of QQ's DES.
const SBOX2: [u8; 64] = [
    15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10, 3, 13, 4, 7, 15, 2, 8, 15, 12, 0, 1, 10,
    6, 9, 11, 5, 0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15, 13, 8, 10, 1, 3, 15, 4, 2,
    11, 6, 7, 12, 0, 5, 14, 9,
];
const SBOX3: [u8; 64] = [
    10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8, 13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5, 14,
    12, 11, 15, 1, 13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7, 1, 10, 13, 0, 6, 9, 8, 7,
    4, 15, 14, 3, 11, 5, 2, 12,
];
// Row 3 holds two 10s — same intentional corruption.
const SBOX4: [u8; 64] = [
    7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15, 13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2, 12, 1,
    10, 14, 9, 10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4, 3, 15, 0, 6, 10, 10, 13, 8, 9,
    4, 5, 11, 12, 7, 2, 14,
];
const SBOX5: [u8; 64] = [
    2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9, 14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15, 10,
    3, 9, 8, 6, 4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14, 11, 8, 12, 7, 1, 14, 2, 13, 6,
    15, 0, 9, 10, 4, 5, 3,
];
const SBOX6: [u8; 64] = [
    12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11, 10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13, 14,
    0, 11, 3, 8, 9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6, 4, 3, 2, 12, 9, 5, 15, 10,
    11, 14, 1, 7, 6, 0, 8, 13,
];
const SBOX7: [u8; 64] = [
    4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1, 13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5, 12,
    2, 15, 8, 6, 1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2, 6, 11, 13, 8, 1, 4, 10, 7, 9,
    5, 0, 15, 14, 2, 3, 12,
];
const SBOX8: [u8; 64] = [
    13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7, 1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6, 11,
    0, 14, 9, 2, 7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8, 2, 1, 14, 7, 4, 10, 8, 13,
    15, 12, 9, 0, 3, 5, 6, 11,
];

/// Standard DES initial permutation, as 0-based source bit indices.
const IP_TABLE: [usize; 64] = [
    57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3, 61, 53, 45, 37, 29, 21, 13, 5, 63,
    55, 47, 39, 31, 23, 15, 7, 56, 48, 40, 32, 24, 16, 8, 0, 58, 50, 42, 34, 26, 18, 10, 2, 60, 52,
    44, 36, 28, 20, 12, 4, 62, 54, 46, 38, 30, 22, 14, 6,
];

const KEY_PERM_C: [usize; 28] = [
    56, 48, 40, 32, 24, 16, 8, 0, 57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59,
    51, 43, 35,
];
const KEY_PERM_D: [usize; 28] = [
    62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29, 21, 13, 5, 60, 52, 44, 36, 28, 20, 12, 4, 27,
    19, 11, 3,
];
const KEY_COMPRESSION: [usize; 48] = [
    13, 16, 10, 23, 0, 4, 2, 27, 14, 5, 20, 9, 22, 18, 11, 3, 25, 7, 15, 6, 26, 19, 12, 1, 40, 51,
    30, 36, 46, 54, 29, 39, 50, 44, 32, 47, 43, 48, 38, 55, 33, 52, 45, 41, 49, 35, 28, 31,
];
const KEY_RND_SHIFT: [u32; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];

/// C's `BITNUM(a, b, c)` — bit `b` of an 8-byte block, shifted left by `c`.
fn bitnum(a: &[u8], b: usize, c: u32) -> u32 {
    let index = ((b >> 5) << 2) + 3 - ((b % 32) >> 3);
    ((((a[index] >> (7 - (b % 8))) & 1) as u32) << c) & 0xffff_ffff
}

/// C's `BITNUMINTR(a, b, c)` — bit `b` of a 32-bit word, shifted left by `c`.
fn bitnum_intr(a: u32, b: u32, c: u32) -> u32 {
    (((a >> (31 - b)) & 1) << c) & 0xffff_ffff
}

/// C's `BITNUMINTL(a, b, c)` — carry the leftmost bit after shifting left by `b`.
fn bitnum_intl(a: u32, b: u32, c: u32) -> u32 {
    ((a.wrapping_shl(b) & 0x8000_0000) >> c) & 0xffff_ffff
}

/// C's `SBOXBIT(a)` — swap the outer bits with the row selector bits.
fn sbox_bit(a: u32) -> usize {
    ((a & 0x20) | ((a & 0x1f) >> 1) | ((a & 0x01) << 4)) as usize
}

fn initial_permutation(input: &[u8]) -> (u32, u32) {
    let mut lo = 0u32;
    let mut hi = 0u32;
    for k in 0..64 {
        let bit = bitnum(input, IP_TABLE[k], 0);
        if k < 32 {
            lo |= bit << (31 - k);
        } else {
            hi |= bit << (63 - k);
        }
    }
    (lo, hi)
}

/// Ported literally from the C reference (bit order is deliberately unusual).
fn inverse_initial_permutation(state: (u32, u32), out: &mut [u8]) {
    let (s0, s1) = state;
    out[3] = (bitnum_intr(s1, 7, 7)
        | bitnum_intr(s0, 7, 6)
        | bitnum_intr(s1, 15, 5)
        | bitnum_intr(s0, 15, 4)
        | bitnum_intr(s1, 23, 3)
        | bitnum_intr(s0, 23, 2)
        | bitnum_intr(s1, 31, 1)
        | bitnum_intr(s0, 31, 0)) as u8;
    out[2] = (bitnum_intr(s1, 6, 7)
        | bitnum_intr(s0, 6, 6)
        | bitnum_intr(s1, 14, 5)
        | bitnum_intr(s0, 14, 4)
        | bitnum_intr(s1, 22, 3)
        | bitnum_intr(s0, 22, 2)
        | bitnum_intr(s1, 30, 1)
        | bitnum_intr(s0, 30, 0)) as u8;
    out[1] = (bitnum_intr(s1, 5, 7)
        | bitnum_intr(s0, 5, 6)
        | bitnum_intr(s1, 13, 5)
        | bitnum_intr(s0, 13, 4)
        | bitnum_intr(s1, 21, 3)
        | bitnum_intr(s0, 21, 2)
        | bitnum_intr(s1, 29, 1)
        | bitnum_intr(s0, 29, 0)) as u8;
    out[0] = (bitnum_intr(s1, 4, 7)
        | bitnum_intr(s0, 4, 6)
        | bitnum_intr(s1, 12, 5)
        | bitnum_intr(s0, 12, 4)
        | bitnum_intr(s1, 20, 3)
        | bitnum_intr(s0, 20, 2)
        | bitnum_intr(s1, 28, 1)
        | bitnum_intr(s0, 28, 0)) as u8;
    out[7] = (bitnum_intr(s1, 3, 7)
        | bitnum_intr(s0, 3, 6)
        | bitnum_intr(s1, 11, 5)
        | bitnum_intr(s0, 11, 4)
        | bitnum_intr(s1, 19, 3)
        | bitnum_intr(s0, 19, 2)
        | bitnum_intr(s1, 27, 1)
        | bitnum_intr(s0, 27, 0)) as u8;
    out[6] = (bitnum_intr(s1, 2, 7)
        | bitnum_intr(s0, 2, 6)
        | bitnum_intr(s1, 10, 5)
        | bitnum_intr(s0, 10, 4)
        | bitnum_intr(s1, 18, 3)
        | bitnum_intr(s0, 18, 2)
        | bitnum_intr(s1, 26, 1)
        | bitnum_intr(s0, 26, 0)) as u8;
    out[5] = (bitnum_intr(s1, 1, 7)
        | bitnum_intr(s0, 1, 6)
        | bitnum_intr(s1, 9, 5)
        | bitnum_intr(s0, 9, 4)
        | bitnum_intr(s1, 17, 3)
        | bitnum_intr(s0, 17, 2)
        | bitnum_intr(s1, 25, 1)
        | bitnum_intr(s0, 25, 0)) as u8;
    out[4] = (bitnum_intr(s1, 0, 7)
        | bitnum_intr(s0, 0, 6)
        | bitnum_intr(s1, 8, 5)
        | bitnum_intr(s0, 8, 4)
        | bitnum_intr(s1, 16, 3)
        | bitnum_intr(s0, 16, 2)
        | bitnum_intr(s1, 24, 1)
        | bitnum_intr(s0, 24, 0)) as u8;
}

/// The DES round function `f(state, subkey)`.
fn feistel(state: u32, key: &[u8]) -> u32 {
    // Expansion permutation, split across two words.
    let t1 = bitnum_intl(state, 31, 0)
        | ((state & 0xf000_0000) >> 1)
        | bitnum_intl(state, 4, 5)
        | bitnum_intl(state, 3, 6)
        | ((state & 0x0f00_0000) >> 3)
        | bitnum_intl(state, 8, 11)
        | bitnum_intl(state, 7, 12)
        | ((state & 0x00f0_0000) >> 5)
        | bitnum_intl(state, 12, 17)
        | bitnum_intl(state, 11, 18)
        | ((state & 0x000f_0000) >> 7)
        | bitnum_intl(state, 16, 23);
    let t2 = bitnum_intl(state, 15, 0)
        | ((state & 0x0000_f000) << 15)
        | bitnum_intl(state, 20, 5)
        | bitnum_intl(state, 19, 6)
        | ((state & 0x0000_0f00) << 13)
        | bitnum_intl(state, 24, 11)
        | bitnum_intl(state, 23, 12)
        | ((state & 0x0000_00f0) << 11)
        | bitnum_intl(state, 28, 17)
        | bitnum_intl(state, 27, 18)
        | ((state & 0x0000_000f) << 9)
        | bitnum_intl(state, 0, 23);

    // Key XOR.
    let l0 = ((t1 >> 24) & 0xff) ^ key[0] as u32;
    let l1 = ((t1 >> 16) & 0xff) ^ key[1] as u32;
    let l2 = ((t1 >> 8) & 0xff) ^ key[2] as u32;
    let l3 = ((t2 >> 24) & 0xff) ^ key[3] as u32;
    let l4 = ((t2 >> 16) & 0xff) ^ key[4] as u32;
    let l5 = ((t2 >> 8) & 0xff) ^ key[5] as u32;

    // S-box permutation.
    let mut out = ((SBOX1[sbox_bit(l0 >> 2)] as u32) << 28)
        | ((SBOX2[sbox_bit(((l0 & 0x03) << 4) | (l1 >> 4))] as u32) << 24)
        | ((SBOX3[sbox_bit(((l1 & 0x0f) << 2) | (l2 >> 6))] as u32) << 20)
        | ((SBOX4[sbox_bit(l2 & 0x3f)] as u32) << 16)
        | ((SBOX5[sbox_bit(l3 >> 2)] as u32) << 12)
        | ((SBOX6[sbox_bit(((l3 & 0x03) << 4) | (l4 >> 4))] as u32) << 8)
        | ((SBOX7[sbox_bit(((l4 & 0x0f) << 2) | (l5 >> 6))] as u32) << 4)
        | SBOX8[sbox_bit(l5 & 0x3f)] as u32;

    // P-box permutation.
    out = bitnum_intl(out, 15, 0)
        | bitnum_intl(out, 6, 1)
        | bitnum_intl(out, 19, 2)
        | bitnum_intl(out, 20, 3)
        | bitnum_intl(out, 28, 4)
        | bitnum_intl(out, 11, 5)
        | bitnum_intl(out, 27, 6)
        | bitnum_intl(out, 16, 7)
        | bitnum_intl(out, 0, 8)
        | bitnum_intl(out, 14, 9)
        | bitnum_intl(out, 22, 10)
        | bitnum_intl(out, 25, 11)
        | bitnum_intl(out, 4, 12)
        | bitnum_intl(out, 17, 13)
        | bitnum_intl(out, 30, 14)
        | bitnum_intl(out, 9, 15)
        | bitnum_intl(out, 1, 16)
        | bitnum_intl(out, 7, 17)
        | bitnum_intl(out, 23, 18)
        | bitnum_intl(out, 13, 19)
        | bitnum_intl(out, 31, 20)
        | bitnum_intl(out, 26, 21)
        | bitnum_intl(out, 2, 22)
        | bitnum_intl(out, 8, 23)
        | bitnum_intl(out, 18, 24)
        | bitnum_intl(out, 12, 25)
        | bitnum_intl(out, 29, 26)
        | bitnum_intl(out, 5, 27)
        | bitnum_intl(out, 21, 28)
        | bitnum_intl(out, 10, 29)
        | bitnum_intl(out, 3, 30)
        | bitnum_intl(out, 24, 31);

    out & 0xffff_ffff
}

/**
 * Build the 16 six-byte subkeys. The `& 0xfffffff0` mask (instead of the
 * standard `0x0fffffff`) is what makes this DES incompatible with real DES.
 */
fn des_key_setup(key: &[u8], decrypt: bool) -> [u8; 96] {
    let mut c = 0u32;
    let mut d = 0u32;
    for (i, bit) in KEY_PERM_C.iter().enumerate() {
        c |= bitnum(key, *bit, 31 - i as u32);
    }
    for (i, bit) in KEY_PERM_D.iter().enumerate() {
        d |= bitnum(key, *bit, 31 - i as u32);
    }

    let mut schedule = [0u8; 96];
    for i in 0..16 {
        let shift = KEY_RND_SHIFT[i];
        c = ((c.wrapping_shl(shift) | (c >> (28 - shift))) & 0xffff_fff0) & 0xffff_ffff;
        d = ((d.wrapping_shl(shift) | (d >> (28 - shift))) & 0xffff_fff0) & 0xffff_ffff;

        let slot = (if decrypt { 15 - i } else { i }) * 6;
        let mut j = 0;
        while j < 24 {
            schedule[slot + (j >> 3)] |= bitnum_intr(c, KEY_COMPRESSION[j] as u32, 7 - (j % 8) as u32) as u8;
            j += 1;
        }
        while j < 48 {
            schedule[slot + (j >> 3)] |=
                bitnum_intr(d, (KEY_COMPRESSION[j] - 27) as u32, 7 - (j % 8) as u32) as u8;
            j += 1;
        }
    }
    schedule
}

/// Encrypt/decrypt one 8-byte block in place.
fn des_crypt_block(input: &mut [u8], schedule: &[u8], offset: usize) {
    let (mut s0, mut s1) = initial_permutation(&input[offset..offset + 8]);

    for idx in 0..15 {
        let t = s1;
        s1 = (feistel(s1, &schedule[idx * 6..idx * 6 + 6]) ^ s0) & 0xffff_ffff;
        s0 = t;
    }
    s0 = (feistel(s1, &schedule[15 * 6..15 * 6 + 6]) ^ s0) & 0xffff_ffff;

    let mut out = [0u8; 8];
    inverse_initial_permutation((s0, s1), &mut out);
    input[offset..offset + 8].copy_from_slice(&out);
}

/// Apply one key pass over every 8-byte block.
fn des_pass(bytes: &mut [u8], key: &[u8], decrypt: bool) {
    let schedule = des_key_setup(key, decrypt);
    let mut offset = 0;
    while offset + 8 <= bytes.len() {
        des_crypt_block(bytes, &schedule, offset);
        offset += 8;
    }
}

fn hex_to_bytes(hex: &str) -> Result<Vec<u8>, AppError> {
    let clean: String = hex.chars().filter(|char| !char.is_whitespace()).collect();
    if clean.len() % 2 != 0 {
        return Err(AppError::other("QRC 载荷不是有效的十六进制"));
    }
    let mut bytes = Vec::with_capacity(clean.len() / 2);
    let raw = clean.as_bytes();
    for index in (0..raw.len()).step_by(2) {
        let high = (raw[index] as char)
            .to_digit(16)
            .ok_or_else(|| AppError::other("QRC 载荷不是有效的十六进制"))?;
        let low = (raw[index + 1] as char)
            .to_digit(16)
            .ok_or_else(|| AppError::other("QRC 载荷不是有效的十六进制"))?;
        bytes.push(((high << 4) | low) as u8);
    }
    Ok(bytes)
}

fn inflate(data: &[u8]) -> Result<Vec<u8>, AppError> {
    let has_zlib_header =
        data.len() >= 2 && (data[0] & 0x0f) == 8 && ((data[0] as u16) << 8 | data[1] as u16) % 31 == 0;

    let mut output = Vec::new();
    let result = if has_zlib_header {
        ZlibDecoder::new(data).read_to_end(&mut output)
    } else {
        DeflateDecoder::new(data).read_to_end(&mut output)
    };
    result.map_err(|error| AppError::other(format!("QRC 解压失败：{error}")))?;
    Ok(output)
}

/**
 * Decrypt a QQ QRC hex payload into word-by-word lyric text.
 *
 * Returns an error when the payload is not valid QRC (bad hex, failed DES or
 * inflate).
 */
pub fn decrypt_qrc(hex: &str) -> Result<String, AppError> {
    let mut bytes = hex_to_bytes(hex)?;
    if bytes.is_empty() || bytes.len() % 8 != 0 {
        return Err(AppError::other("QRC 载荷长度不是 8 字节的整数倍"));
    }

    des_pass(&mut bytes, &KEY1, true);
    des_pass(&mut bytes, &KEY2, false);
    des_pass(&mut bytes, &KEY3, true);

    let plain = inflate(&bytes)?;
    Ok(String::from_utf8_lossy(&plain).into_owned())
}
