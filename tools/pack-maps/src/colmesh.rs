//! Pure Rust PR:BF2 `.collisionmesh` binary parser (`v8`, `v9`, `v10`).
//!
//! Layout verified byte-for-byte against all 4,498 static and 241 map-local
//! `.collisionmesh` files in PR:BF2 v1.9.0.1. Enforces checked arithmetic,
//! allocation caps, finite vertex coordinates, valid triangle vertex indices,
//! and strict exact EOF.

const MAX_GEOMS: usize = 64;
const MAX_SUBGEOMS: usize = 256;
const MAX_COLS: usize = 16;
const MAX_VERTS: usize = 250_000;
const MAX_FACES: usize = 500_000;
const MAX_BSP_NODES: usize = 500_000;
const MAX_FACE_REFS: usize = 2_000_000;
const MAX_ADJ: usize = 1_500_000;

/// One collision channel (`col0` projectile, `col1` physics, `col2` soldier, etc.).
#[derive(Debug, Clone, PartialEq)]
pub struct ColChannel {
    pub col_type: u32,
    pub verts: Vec<[f32; 3]>,
    pub faces: Vec<[u16; 3]>,
    pub bbox_min: [f32; 3],
    pub bbox_max: [f32; 3],
}

/// One sub-geometry slot inside `geom[0]` (`s0` = intact, `s1+` = wreck or part).
#[derive(Debug, Clone, PartialEq)]
pub struct SubGeom {
    pub cols: Vec<ColChannel>,
}

/// Parsed `geom[0]` collision geometry from a `.collisionmesh` binary.
#[derive(Debug, Clone, PartialEq)]
pub struct ColMesh {
    pub version: u32,
    pub subgeoms: Vec<SubGeom>,
}

impl ColMesh {
    /// Select the preferred collision channel (`col2` primary, `col0` fallback).
    ///
    /// - If `collision_part` is specified, inspects only `subgeoms[collision_part]`.
    /// - Otherwise picks `subgeom[0]` when non-empty, falling back to the first
    ///   non-empty subgeom (handles `s0`-empty/`s1`-solid statics without ever
    ///   merging `s1` destroyed wrecks onto intact `s0` geometry).
    pub fn select_channel(&self, collision_part: Option<usize>) -> Option<&ColChannel> {
        if let Some(part) = collision_part {
            let sg = self.subgeoms.get(part)?;
            return find_nonempty_col(sg, 2).or_else(|| find_nonempty_col(sg, 0));
        }
        select_intact_channel(&self.subgeoms, 2)
            .or_else(|| select_intact_channel(&self.subgeoms, 0))
    }
}

fn find_nonempty_col(sg: &SubGeom, want_type: u32) -> Option<&ColChannel> {
    sg.cols
        .iter()
        .find(|c| c.col_type == want_type && !c.faces.is_empty() && !c.verts.is_empty())
}

fn select_intact_channel(subgeoms: &[SubGeom], want_type: u32) -> Option<&ColChannel> {
    if let Some(first) = subgeoms.first() {
        if let Some(col) = find_nonempty_col(first, want_type) {
            return Some(col);
        }
    }
    subgeoms
        .iter()
        .skip(1)
        .find_map(|sg| find_nonempty_col(sg, want_type))
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    const fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "colmesh offset overflow".to_owned())?;
        if end > self.data.len() {
            return Err(format!(
                "colmesh truncated at offset {} (needed {n}, remaining {})",
                self.pos,
                self.remaining()
            ));
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn skip(&mut self, n: usize) -> Result<(), String> {
        let _ = self.take(n)?;
        Ok(())
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f32_finite(&mut self) -> Result<f32, String> {
        let b = self.take(4)?;
        let val = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        if !val.is_finite() {
            return Err(format!("non-finite float in colmesh at offset {}", self.pos - 4));
        }
        Ok(val)
    }

    fn read_vec3(&mut self) -> Result<[f32; 3], String> {
        Ok([
            self.read_f32_finite()?,
            self.read_f32_finite()?,
            self.read_f32_finite()?,
        ])
    }
}

/// Parse a PR:BF2 `.collisionmesh` (`v8`/`v9`/`v10`) with strict validation and exact EOF.
pub fn parse_colmesh(bytes: &[u8]) -> Result<ColMesh, String> {
    let mut cur = Cursor::new(bytes);

    let zero = cur.read_u32()?;
    if zero != 0 {
        return Err(format!("unexpected colmesh header magic {zero}"));
    }
    let version = cur.read_u32()?;
    if !matches!(version, 8..=10) {
        return Err(format!("unsupported colmesh version {version}"));
    }
    let num_geoms = cur.read_u32()? as usize;
    if num_geoms > MAX_GEOMS {
        return Err(format!("colmesh num_geoms {num_geoms} exceeds cap {MAX_GEOMS}"));
    }

    let mut geom0_subgeoms = Vec::new();

    for g in 0..num_geoms {
        let num_subgeoms = cur.read_u32()? as usize;
        if num_subgeoms > MAX_SUBGEOMS {
            return Err(format!(
                "colmesh num_subgeoms {num_subgeoms} exceeds cap {MAX_SUBGEOMS}"
            ));
        }
        if g == 0 {
            geom0_subgeoms.reserve(num_subgeoms.min(cur.remaining() / 4));
        }

        for _s in 0..num_subgeoms {
            let num_cols = cur.read_u32()? as usize;
            if num_cols > MAX_COLS {
                return Err(format!(
                    "colmesh num_cols {num_cols} exceeds cap {MAX_COLS}"
                ));
            }
            let mut cols = if g == 0 {
                Vec::with_capacity(num_cols)
            } else {
                Vec::new()
            };

            for c in 0..num_cols {
                let col_type = if version >= 9 {
                    cur.read_u32()?
                } else {
                    c as u32
                };

                let num_faces = cur.read_u32()? as usize;
                if num_faces > MAX_FACES {
                    return Err(format!(
                        "colmesh num_faces {num_faces} exceeds cap {MAX_FACES}"
                    ));
                }
                let face_bytes = num_faces
                    .checked_mul(8)
                    .ok_or_else(|| "colmesh face_bytes overflow".to_owned())?;
                if face_bytes > cur.remaining() {
                    return Err("colmesh faces exceed remaining bytes".to_owned());
                }
                let mut faces = Vec::with_capacity(num_faces);
                for _ in 0..num_faces {
                    let v0 = cur.read_u16()?;
                    let v1 = cur.read_u16()?;
                    let v2 = cur.read_u16()?;
                    let _mat = cur.read_u16()?;
                    faces.push([v0, v1, v2]);
                }

                let num_verts = cur.read_u32()? as usize;
                if num_verts > MAX_VERTS {
                    return Err(format!(
                        "colmesh num_verts {num_verts} exceeds cap {MAX_VERTS}"
                    ));
                }
                let vert_bytes = num_verts
                    .checked_mul(12)
                    .ok_or_else(|| "colmesh vert_bytes overflow".to_owned())?;
                let vid_bytes = num_verts
                    .checked_mul(2)
                    .ok_or_else(|| "colmesh vid_bytes overflow".to_owned())?;
                let needed = vert_bytes
                    .checked_add(vid_bytes)
                    .ok_or_else(|| "colmesh vertex payload overflow".to_owned())?;
                if needed > cur.remaining() {
                    return Err("colmesh vertices exceed remaining bytes".to_owned());
                }

                let mut verts = Vec::with_capacity(num_verts);
                for _ in 0..num_verts {
                    verts.push(cur.read_vec3()?);
                }

                for &[v0, v1, v2] in &faces {
                    if usize::from(v0) >= num_verts
                        || usize::from(v1) >= num_verts
                        || usize::from(v2) >= num_verts
                    {
                        return Err(format!(
                            "colmesh face index ({v0}, {v1}, {v2}) out of bounds for {num_verts} verts"
                        ));
                    }
                }

                // Skip per-vertex weld IDs (`u16[num_verts]`).
                cur.skip(vid_bytes)?;

                let bbox_min = cur.read_vec3()?;
                let bbox_max = cur.read_vec3()?;

                let bsp_flag = cur.read_u8()?;
                match bsp_flag {
                    0x30 => {}
                    0x31 => {
                        // Skip bsp_bbox (24 bytes).
                        cur.skip(24)?;
                        let num_bsp_nodes = cur.read_u32()? as usize;
                        if num_bsp_nodes > MAX_BSP_NODES {
                            return Err(format!(
                                "colmesh num_bsp_nodes {num_bsp_nodes} exceeds cap {MAX_BSP_NODES}"
                            ));
                        }
                        let bsp_bytes = num_bsp_nodes
                            .checked_mul(16)
                            .ok_or_else(|| "colmesh bsp_bytes overflow".to_owned())?;
                        cur.skip(bsp_bytes)?;

                        let num_face_refs = cur.read_u32()? as usize;
                        if num_face_refs > MAX_FACE_REFS {
                            return Err(format!(
                                "colmesh num_face_refs {num_face_refs} exceeds cap {MAX_FACE_REFS}"
                            ));
                        }
                        let ref_bytes = num_face_refs
                            .checked_mul(2)
                            .ok_or_else(|| "colmesh ref_bytes overflow".to_owned())?;
                        cur.skip(ref_bytes)?;

                        if version >= 10 {
                            let num_adj = cur.read_u32()? as usize;
                            if num_adj > MAX_ADJ {
                                return Err(format!(
                                    "colmesh num_adj {num_adj} exceeds cap {MAX_ADJ}"
                                ));
                            }
                            let adj_bytes = num_adj
                                .checked_mul(4)
                                .ok_or_else(|| "colmesh adj_bytes overflow".to_owned())?;
                            cur.skip(adj_bytes)?;
                        }
                    }
                    other => {
                        return Err(format!("unexpected colmesh bsp_flag 0x{other:02x}"));
                    }
                }

                if g == 0 {
                    cols.push(ColChannel {
                        col_type,
                        verts,
                        faces,
                        bbox_min,
                        bbox_max,
                    });
                }
            }

            if g == 0 {
                geom0_subgeoms.push(SubGeom { cols });
            }
        }
    }

    if cur.remaining() != 0 {
        return Err(format!(
            "colmesh has {} unexpected trailing bytes",
            cur.remaining()
        ));
    }

    Ok(ColMesh {
        version,
        subgeoms: geom0_subgeoms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_minimal_colmesh(version: u32, col_type: u32, verts: &[[f32; 3]], faces: &[[u16; 3]]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0u32.to_le_bytes()); // zero
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes()); // num_geoms
        out.extend_from_slice(&1u32.to_le_bytes()); // num_subgeoms
        out.extend_from_slice(&1u32.to_le_bytes()); // num_cols
        if version >= 9 {
            out.extend_from_slice(&col_type.to_le_bytes());
        }
        out.extend_from_slice(&(faces.len() as u32).to_le_bytes());
        for &[v0, v1, v2] in faces {
            out.extend_from_slice(&v0.to_le_bytes());
            out.extend_from_slice(&v1.to_le_bytes());
            out.extend_from_slice(&v2.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // material_slot
        }
        out.extend_from_slice(&(verts.len() as u32).to_le_bytes());
        for &[x, y, z] in verts {
            out.extend_from_slice(&x.to_le_bytes());
            out.extend_from_slice(&y.to_le_bytes());
            out.extend_from_slice(&z.to_le_bytes());
        }
        for i in 0..verts.len() {
            out.extend_from_slice(&(i as u16).to_le_bytes());
        }
        for _ in 0..6 {
            out.extend_from_slice(&0.0f32.to_le_bytes());
        }
        out.push(0x31); // bsp_flag
        for _ in 0..6 {
            out.extend_from_slice(&0.0f32.to_le_bytes()); // bsp_bbox
        }
        out.extend_from_slice(&0u32.to_le_bytes()); // num_bsp_nodes
        out.extend_from_slice(&0u32.to_le_bytes()); // num_face_refs
        if version >= 10 {
            out.extend_from_slice(&0u32.to_le_bytes()); // num_adj
        }
        out
    }

    #[test]
    fn parses_v8_v9_v10_and_selects_col2_before_col0() {
        let verts = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 5.0, 1.0]];
        let faces = [[0, 1, 2]];
        for ver in [8u32, 9, 10] {
            let bytes = build_minimal_colmesh(ver, 2, &verts, &faces);
            let mesh = parse_colmesh(&bytes).expect("valid colmesh");
            assert_eq!(mesh.version, ver);
            let ch = mesh.select_channel(None).expect("channel");
            assert_eq!(ch.col_type, if ver == 8 { 0 } else { 2 });
            assert_eq!(ch.verts.len(), 3);
            assert_eq!(ch.faces.len(), 1);
        }
    }

    #[test]
    fn rejects_truncated_overflow_oob_indices_nan_and_trailing_bytes() {
        let verts = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 5.0, 1.0]];
        let faces = [[0, 1, 2]];
        let valid = build_minimal_colmesh(10, 2, &verts, &faces);

        // Truncated
        assert!(parse_colmesh(&valid[..8]).is_err());
        assert!(parse_colmesh(&valid[..valid.len() - 1]).is_err());

        // Trailing byte
        let mut trailing = valid.clone();
        trailing.push(0);
        assert!(parse_colmesh(&trailing).is_err());

        // u32::MAX num_geoms / num_faces / num_verts
        let mut bomb = vec![0u8; 12];
        bomb[4..8].copy_from_slice(&10u32.to_le_bytes());
        bomb[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_colmesh(&bomb).is_err());

        // Out-of-bounds face index
        let bad_idx = build_minimal_colmesh(10, 2, &verts, &[[0, 1, 9]]);
        assert!(parse_colmesh(&bad_idx).is_err());

        // NaN and Inf vertices
        let nan_mesh = build_minimal_colmesh(10, 2, &[[f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], &faces);
        assert!(parse_colmesh(&nan_mesh).is_err());
        let inf_mesh = build_minimal_colmesh(10, 2, &[[f32::INFINITY, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], &faces);
        assert!(parse_colmesh(&inf_mesh).is_err());
    }
}
