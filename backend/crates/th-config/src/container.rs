//! Erasure-coded on-disk container for `config.json`.
//!
//! The encrypted config envelope (the JSON with the PBKDF2 salt, nonce and
//! AES-GCM ciphertext) is stored in a fixed-layout binary container split
//! into 512-byte blocks protected by Reed–Solomon parity over GF(256)
//! (40 data + 6 parity blocks, Cauchy matrix — MDS): any 6 blocks anywhere in
//! the file can be lost or corrupted and rebuilt — a bad 512-byte sector or a
//! 4 KiB sector failure is fully covered.
//!
//! Layout (little-endian):
//! ```text
//!   0    header copy A (64 B)        magic "THCFG1\0\0", version, block size,
//!   64   header copy B (64 B)        data/parity block counts, payload length,
//!                                    CRC32 of the block-CRC table, header CRC32
//!   128  block-CRC table copy A      n × u32 (CRC32 of each block)
//!   128+ table copy B                (the two copies protect each other)
//!   512  blocks: 40 data + 6 parity  512 B each
//! ```
//! Every block's CRC32 is stored in both tables: the first copy whose own CRC
//! (from a valid header copy) matches is trusted; blocks whose CRC then does
//! not match are treated as erasures and reconstructed by RS decoding. The
//! payload's integrity is finally authenticated by the AES-GCM tag.

const MAGIC: &[u8; 8] = b"THCFG1\0\0";
const VERSION: u32 = 1;
pub const BLOCK_SIZE: usize = 512;
pub const DATA_BLOCKS: usize = 40;
pub const PARITY_BLOCKS: usize = 6;
pub const TOTAL_BLOCKS: usize = DATA_BLOCKS + PARITY_BLOCKS;
const HEADER_SIZE: usize = 64;
const HEADER_A: usize = 0;
const HEADER_B: usize = 64;
const CRC_TABLE_A: usize = 128;
const CRC_TABLE_B: usize = CRC_TABLE_A + TOTAL_BLOCKS * 4; // 184
pub const BLOCKS_OFFSET: usize = 512;
pub const CONTAINER_SIZE: usize = BLOCKS_OFFSET + TOTAL_BLOCKS * BLOCK_SIZE;
/// The largest payload the container holds (40 × 512 bytes).
pub const MAX_PAYLOAD: usize = DATA_BLOCKS * BLOCK_SIZE;

/// CRC32 (IEEE, reflected) — the per-block check.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

// ---------------------------------------------------------------------------
// GF(256) arithmetic and the Cauchy Reed–Solomon code
// ---------------------------------------------------------------------------

struct Gf {
    exp: [u8; 512],
    log: [u8; 256],
}

fn gf() -> &'static Gf {
    use std::sync::OnceLock;
    static GF: OnceLock<Gf> = OnceLock::new();
    GF.get_or_init(|| {
        let mut exp = [0u8; 512];
        let mut log = [0u8; 256];
        let mut x: u16 = 1;
        for i in 0..255 {
            exp[i] = x as u8;
            log[x as usize] = i as u8;
            x <<= 1;
            if x & 0x100 != 0 {
                x ^= 0x11d;
            }
        }
        for i in 255..512 {
            exp[i] = exp[i - 255];
        }
        Gf { exp, log }
    })
}

fn gf_mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    let g = gf();
    g.exp[g.log[a as usize] as usize + g.log[b as usize] as usize]
}

fn gf_inv(a: u8) -> u8 {
    let g = gf();
    debug_assert!(a != 0);
    g.exp[255 - g.log[a as usize] as usize]
}

/// The systematic generator matrix: rows 0..DATA_BLOCKS are the identity (the
/// data blocks), rows DATA_BLOCKS..TOTAL_BLOCKS are Cauchy parity rows
/// `P_i = Σ D_j / (x_i ⊕ y_j)` with `x_i = DATA_BLOCKS + i`, `y_j = j`
/// (distinct in GF(256) → every square submatrix is invertible: MDS).
fn generator_row(row: usize, col: usize) -> u8 {
    if row == col {
        return 1;
    }
    if row < DATA_BLOCKS {
        return 0;
    }
    let x = (DATA_BLOCKS + (row - DATA_BLOCKS)) as u8;
    let y = col as u8;
    gf_inv(x ^ y)
}

/// Rebuilds the DATA_BLOCKS data blocks from any DATA_BLOCKS intact blocks
/// (data or parity). `blocks[i]` is `None` for a missing/corrupt block.
fn rs_recover(mut blocks: Vec<Option<Vec<u8>>>) -> Option<Vec<Vec<u8>>> {
    let available: Vec<usize> = (0..TOTAL_BLOCKS).filter(|&i| blocks[i].is_some()).collect();
    if available.len() < DATA_BLOCKS {
        return None;
    }
    // If every data block is intact there is nothing to decode.
    if (0..DATA_BLOCKS).all(|i| blocks[i].is_some()) {
        return Some(
            (0..DATA_BLOCKS)
                .map(|i| blocks[i].take().unwrap())
                .collect(),
        );
    }
    let use_rows = &available[..DATA_BLOCKS];
    // The recovered data blocks: solve the k×k system row by row (per byte).
    // x[c] = Σ_r inv(A)[c][r] · block[use_rows[r]].
    // Build A^T inverse: compute inverse of A where A[r][c] = M[use_rows[r]][c].
    let mut a: Vec<Vec<u8>> = use_rows
        .iter()
        .map(|&r| (0..DATA_BLOCKS).map(|c| generator_row(r, c)).collect())
        .collect();
    // Invert A via Gauss–Jordan on [A | I].
    let n = DATA_BLOCKS;
    let mut inv = vec![vec![0u8; n]; n];
    for i in 0..n {
        inv[i][i] = 1;
    }
    for col in 0..n {
        let pivot = (col..n).find(|&r| a[r][col] != 0)?;
        a.swap(col, pivot);
        inv.swap(col, pivot);
        let p = gf_inv(a[col][col]);
        for c in 0..n {
            a[col][c] = gf_mul(a[col][c], p);
            inv[col][c] = gf_mul(inv[col][c], p);
        }
        for r in 0..n {
            if r == col || a[r][col] == 0 {
                continue;
            }
            let f = a[r][col];
            for c in 0..n {
                a[r][c] ^= gf_mul(f, a[col][c]);
                inv[r][c] ^= gf_mul(f, inv[col][c]);
            }
        }
    }
    // data[c] = Σ_r inv[c][r] · block[use_rows[r]]   (bytewise)
    let mut data = vec![vec![0u8; BLOCK_SIZE]; DATA_BLOCKS];
    for (ri, &row) in use_rows.iter().enumerate() {
        let blk = blocks[row].as_ref()?;
        for c in 0..DATA_BLOCKS {
            let coef = inv[c][ri];
            if coef == 0 {
                continue;
            }
            for (byte, out) in blk.iter().zip(data[c].iter_mut()) {
                *out ^= gf_mul(coef, *byte);
            }
        }
    }
    Some(data)
}

// ---------------------------------------------------------------------------
// Encode / decode the container
// ---------------------------------------------------------------------------

fn put_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn get_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

struct Header {
    payload_len: usize,
    crc_table_crc: u32,
}

fn encode_header(payload_len: usize, crc_table_crc: u32) -> [u8; HEADER_SIZE] {
    let mut h = [0u8; HEADER_SIZE];
    h[..8].copy_from_slice(MAGIC);
    put_u32(&mut h, 8, VERSION);
    put_u32(&mut h, 12, BLOCK_SIZE as u32);
    put_u32(&mut h, 16, DATA_BLOCKS as u32);
    put_u32(&mut h, 20, PARITY_BLOCKS as u32);
    put_u32(&mut h, 24, payload_len as u32);
    put_u32(&mut h, 28, crc_table_crc);
    let crc = crc32(&h[..HEADER_SIZE - 4]);
    put_u32(&mut h, HEADER_SIZE - 4, crc);
    h
}

fn parse_header(buf: &[u8], off: usize) -> Option<Header> {
    let h = buf.get(off..off + HEADER_SIZE)?;
    if &h[..8] != MAGIC {
        return None;
    }
    if crc32(&h[..HEADER_SIZE - 4]) != get_u32(h, HEADER_SIZE - 4) {
        return None;
    }
    if get_u32(h, 8) != VERSION
        || get_u32(h, 12) as usize != BLOCK_SIZE
        || get_u32(h, 16) as usize != DATA_BLOCKS
        || get_u32(h, 20) as usize != PARITY_BLOCKS
    {
        return None;
    }
    let payload_len = get_u32(h, 24) as usize;
    if payload_len > MAX_PAYLOAD {
        return None;
    }
    Some(Header {
        payload_len,
        crc_table_crc: get_u32(h, 28),
    })
}

/// Whether `data` looks like a container: the right size and either the magic
/// at the start or an intact header copy at `HEADER_B` (copy A may be gone).
pub fn looks_like_container(data: &[u8]) -> bool {
    data.len() >= CONTAINER_SIZE && (&data[..8] == MAGIC || parse_header(data, HEADER_B).is_some())
}

/// Encodes `payload` (the encrypted envelope JSON) into the container bytes.
pub fn encode(payload: &[u8]) -> Result<Vec<u8>, String> {
    if payload.len() > MAX_PAYLOAD {
        return Err(format!(
            "payload {} exceeds the container capacity {MAX_PAYLOAD}",
            payload.len()
        ));
    }
    let mut data = vec![vec![0u8; BLOCK_SIZE]; DATA_BLOCKS];
    for (i, chunk) in payload.chunks(BLOCK_SIZE).enumerate() {
        data[i][..chunk.len()].copy_from_slice(chunk);
    }
    let mut out = vec![0u8; CONTAINER_SIZE];
    // Parity blocks.
    let mut parity = vec![vec![0u8; BLOCK_SIZE]; PARITY_BLOCKS];
    for i in 0..PARITY_BLOCKS {
        let row = DATA_BLOCKS + i;
        for j in 0..DATA_BLOCKS {
            let coef = generator_row(row, j);
            if coef == 0 {
                continue;
            }
            for (outb, inb) in parity[i].iter_mut().zip(data[j].iter()) {
                *outb ^= gf_mul(coef, *inb);
            }
        }
    }
    // Block CRCs (data + parity) → two copies of the table.
    let mut table = Vec::with_capacity(TOTAL_BLOCKS * 4);
    for blk in data.iter().chain(parity.iter()) {
        table.extend_from_slice(&crc32(blk).to_le_bytes());
    }
    let table_crc = crc32(&table);
    let header = encode_header(payload.len(), table_crc);
    out[HEADER_A..HEADER_A + HEADER_SIZE].copy_from_slice(&header);
    out[HEADER_B..HEADER_B + HEADER_SIZE].copy_from_slice(&header);
    out[CRC_TABLE_A..CRC_TABLE_A + table.len()].copy_from_slice(&table);
    out[CRC_TABLE_B..CRC_TABLE_B + table.len()].copy_from_slice(&table);
    for (i, blk) in data.iter().chain(parity.iter()).enumerate() {
        let off = BLOCKS_OFFSET + i * BLOCK_SIZE;
        out[off..off + BLOCK_SIZE].copy_from_slice(blk);
    }
    Ok(out)
}

/// Decodes a container, rebuilding lost/corrupted blocks with Reed–Solomon.
pub fn decode(buf: &[u8]) -> Result<Vec<u8>, String> {
    if buf.len() < CONTAINER_SIZE {
        return Err(format!("container too short ({} bytes)", buf.len()));
    }
    // A valid header copy gives the layout; the other copy is the fallback.
    let header = parse_header(buf, HEADER_A)
        .or_else(|| parse_header(buf, HEADER_B))
        .ok_or_else(|| "container header damaged in both copies".to_string())?;
    // The block-CRC table: take the copy whose CRC matches the header.
    let table = {
        let a = &buf[CRC_TABLE_A..CRC_TABLE_A + TOTAL_BLOCKS * 4];
        let b = &buf[CRC_TABLE_B..CRC_TABLE_B + TOTAL_BLOCKS * 4];
        if crc32(a) == header.crc_table_crc {
            a.to_vec()
        } else if crc32(b) == header.crc_table_crc {
            b.to_vec()
        } else {
            return Err("container CRC table damaged in both copies".to_string());
        }
    };
    // Per-block CRC check → blocks with a bad CRC (or missing) are erasures.
    let mut blocks: Vec<Option<Vec<u8>>> = Vec::with_capacity(TOTAL_BLOCKS);
    for i in 0..TOTAL_BLOCKS {
        let off = BLOCKS_OFFSET + i * BLOCK_SIZE;
        let blk = &buf[off..off + BLOCK_SIZE];
        let want = get_u32(&table, i * 4);
        if crc32(blk) == want {
            blocks.push(Some(blk.to_vec()));
        } else {
            blocks.push(None);
        }
    }
    let data = rs_recover(blocks)
        .ok_or_else(|| "container too damaged to rebuild (more than 6 blocks lost)".to_string())?;
    let mut payload = Vec::with_capacity(MAX_PAYLOAD);
    for blk in data {
        payload.extend_from_slice(&blk);
    }
    payload.truncate(header.payload_len);
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_holds_arbitrary_payloads() {
        for len in [0usize, 1, 511, 512, 513, 4096, MAX_PAYLOAD] {
            let payload: Vec<u8> = (0..len).map(|i| (i * 37 % 251) as u8).collect();
            let enc = encode(&payload).expect("encode");
            assert_eq!(enc.len(), CONTAINER_SIZE);
            assert!(looks_like_container(&enc));
            assert_eq!(decode(&enc).expect("decode"), payload, "len {len}");
        }
        assert!(
            encode(&vec![0u8; MAX_PAYLOAD + 1]).is_err(),
            "too large payload must fail"
        );
    }

    #[test]
    fn any_six_corrupted_blocks_are_rebuilt() {
        let payload: Vec<u8> = (0..10_000).map(|i| (i * 13 % 251) as u8).collect();
        let good = encode(&payload).expect("encode");
        // Blow away 6 whole 512-byte blocks (a 4 KiB sector failure and more).
        for bad in [
            vec![0usize, 1, 2, 3, 4, 5],  // data blocks only
            vec![0, 10, 20, 30, 39, 45],  // mixed
            vec![40, 41, 42, 43, 44, 45], // parity only
            vec![39, 38, 40, 41, 42, 43], // tail data + parity
        ] {
            let mut enc = good.clone();
            for &b in &bad {
                let off = BLOCKS_OFFSET + b * BLOCK_SIZE;
                for x in &mut enc[off..off + BLOCK_SIZE] {
                    *x ^= 0xA5;
                }
            }
            assert_eq!(
                decode(&enc).expect("recover"),
                payload,
                "bad blocks {bad:?}"
            );
        }
        // One flipped byte in a single block is recovered as well.
        let mut enc = good.clone();
        enc[BLOCKS_OFFSET + 7 * BLOCK_SIZE + 100] ^= 1;
        assert_eq!(decode(&enc).expect("one byte"), payload);
        // A damaged header copy: the other copy is used.
        let mut enc = good.clone();
        for x in &mut enc[HEADER_A..HEADER_A + HEADER_SIZE] {
            *x = 0;
        }
        assert_eq!(decode(&enc).expect("header B"), payload);
        // A damaged block-CRC table copy: the other copy is used.
        let mut enc = good.clone();
        for x in &mut enc[CRC_TABLE_A..CRC_TABLE_A + TOTAL_BLOCKS * 4] {
            *x ^= 0xFF;
        }
        assert_eq!(decode(&enc).expect("crc table B"), payload);
    }

    #[test]
    fn seven_lost_blocks_cannot_be_rebuilt() {
        let payload: Vec<u8> = (0..9000).map(|i| (i % 251) as u8).collect();
        let mut enc = encode(&payload).expect("encode");
        for b in 0..7 {
            let off = BLOCKS_OFFSET + b * BLOCK_SIZE;
            for x in &mut enc[off..off + BLOCK_SIZE] {
                *x = 0;
            }
        }
        assert!(decode(&enc).is_err(), "7 lost blocks must not decode");
    }
}
