use std::io::Read;

use reqwest::Client;

/// Vehicle position from GTFS-RT feed.
#[derive(Debug, Clone)]
pub struct VehiclePosition {
    pub trip_id: Option<String>,
    pub latitude: f64,
    pub longitude: f64,
    pub speed: f32,
    pub bearing: f32,
    pub vehicle_id: Option<String>,
    pub timestamp: u32,
}

/// Parse GTFS-RT VehiclePositions feed and return matching vehicles.
pub async fn fetch_vehicle_positions(
    api_key: &str,
    trip_ids: &[String],
) -> Result<Vec<VehiclePosition>, Box<dyn std::error::Error>> {
    let url = format!(
        "https://opendata.samtrafiken.se/gtfs-rt-sweden/skane/VehiclePositionsSweden.pb?key={}",
        api_key
    );

    let client = Client::builder()
        .build()?;

    let resp = client
        .get(&url)
        .header("Accept-Encoding", "gzip")
        .send()
        .await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await?;
        return Err(format!("HTTP {}: {}", status, body).into());
    }

    let bytes = resp.bytes().await?;
    let positions = parse_feed(&bytes, trip_ids)?;
    Ok(positions)
}

/// Parse the protobuf feed and extract positions for requested trip IDs.
fn parse_feed(
    data: &[u8],
    trip_ids: &[String],
) -> Result<Vec<VehiclePosition>, Box<dyn std::error::Error>> {
    // Decompress gzip
    let mut decoder = flate2::read::GzDecoder::new(data);
    let mut decompressed = Vec::new();
    decoder.read_to_end(&mut decompressed)?;

    let mut positions = Vec::new();
    let mut offset = 0;

    while offset < decompressed.len() {
        let (tag, new_offset) = read_varint(&decompressed, offset)?;
        let field_num = (tag >> 3) as u32;
        let wire_type = (tag & 0x7) as u32;

        if field_num == 2 && wire_type == 2 {
            // FeedEntity
            let (len, len_offset) = read_varint(&decompressed, new_offset)?;
            let entity_data = &decompressed[len_offset..len_offset + len as usize];
            parse_feed_entity(entity_data, trip_ids, &mut positions)?;
            offset = len_offset + len as usize;
        } else {
            offset = skip_field(&decompressed, new_offset, wire_type)?;
        }
    }

    Ok(positions)
}

fn parse_feed_entity(
    data: &[u8],
    trip_ids: &[String],
    positions: &mut Vec<VehiclePosition>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut offset = 0;

    while offset < data.len() {
        let (tag, new_offset) = read_varint(data, offset)?;
        let field_num = (tag >> 3) as u32;
        let wire_type = (tag & 0x7) as u32;

        if field_num == 4 && wire_type == 2 {
            // VehiclePosition (field 4 in FeedEntity)
            let (len, len_offset) = read_varint(data, new_offset)?;
            let vp_data = &data[len_offset..len_offset + len as usize];
            let pos = parse_vehicle_position(vp_data)?;

            if pos.trip_id.as_ref().map_or(false, |id| trip_ids.contains(id)) {
                positions.push(pos);
            }
            offset = len_offset + len as usize;
        } else {
            offset = skip_field(data, new_offset, wire_type)?;
        }
    }

    Ok(())
}

fn parse_vehicle_position(
    data: &[u8],
) -> Result<VehiclePosition, Box<dyn std::error::Error>> {
    let mut pos = VehiclePosition {
        trip_id: None,
        latitude: 0.0,
        longitude: 0.0,
        speed: 0.0,
        bearing: 0.0,
        vehicle_id: None,
        timestamp: 0,
    };

    let mut offset = 0;

    while offset < data.len() {
        let (tag, new_offset) = read_varint(data, offset)?;
        let field_num = (tag >> 3) as u32;
        let wire_type = (tag & 0x7) as u32;

        match field_num {
            1 => {
                // TripDescriptor (nested message)
                let (len, len_offset) = read_varint(data, new_offset)?;
                let trip_data = &data[len_offset..len_offset + len as usize];
                pos.trip_id = parse_trip_id(trip_data)?;
                offset = len_offset + len as usize;
            }
            2 => {
                // Position (nested message)
                let (len, len_offset) = read_varint(data, new_offset)?;
                let pos_data = &data[len_offset..len_offset + len as usize];
                let position = parse_position(pos_data)?;
                pos.latitude = position.0;
                pos.longitude = position.1;
                pos.speed = position.2;
                pos.bearing = position.3;
                offset = len_offset + len as usize;
            }
            5 => {
                // timestamp (varint)
                let (ts, ts_offset) = read_varint(data, new_offset)?;
                pos.timestamp = ts as u32;
                offset = ts_offset;
            }
            8 => {
                // VehicleDescriptor (nested message, field 8)
                let (len, len_offset) = read_varint(data, new_offset)?;
                let veh_data = &data[len_offset..len_offset + len as usize];
                pos.vehicle_id = parse_vehicle_id(veh_data)?;
                offset = len_offset + len as usize;
            }
            _ => {
                offset = skip_field(data, new_offset, wire_type)?;
            }
        }
    }

    Ok(pos)
}

fn parse_trip_id(data: &[u8]) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let mut offset = 0;
    while offset < data.len() {
        let (tag, new_offset) = read_varint(data, offset)?;
        let field_num = (tag >> 3) as u32;
        let wire_type = (tag & 0x7) as u32;

        if field_num == 1 && wire_type == 2 {
            // trip_id (string, field 1 in TripDescriptor)
            let (len, len_offset) = read_varint(data, new_offset)?;
            let trip_id = String::from_utf8_lossy(&data[len_offset..len_offset + len as usize]).to_string();
            return Ok(Some(trip_id));
        }
        offset = skip_field(data, new_offset, wire_type)?;
    }
    Ok(None)
}

fn parse_vehicle_id(data: &[u8]) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let mut offset = 0;
    while offset < data.len() {
        let (tag, new_offset) = read_varint(data, offset)?;
        let field_num = (tag >> 3) as u32;
        let wire_type = (tag & 0x7) as u32;

        if field_num == 1 && wire_type == 2 {
            // id (string)
            let (len, len_offset) = read_varint(data, new_offset)?;
            let id = String::from_utf8_lossy(&data[len_offset..len_offset + len as usize]).to_string();
            return Ok(Some(id));
        }
        offset = skip_field(data, new_offset, wire_type)?;
    }
    Ok(None)
}

fn parse_position(data: &[u8]) -> Result<(f64, f64, f32, f32), Box<dyn std::error::Error>> {
    let mut lat = 0.0;
    let mut lon = 0.0;
    let mut speed = 0.0;
    let mut bearing = 0.0;

    let mut offset = 0;
    while offset < data.len() {
        let (tag, new_offset) = read_varint(data, offset)?;
        let field_num = (tag >> 3) as u32;
        let wire_type = (tag & 0x7) as u32;

        match field_num {
            1 => {
                // latitude (float, 32-bit in Samtrafiken feed)
                if wire_type == 5 {
                    let val = read_fixed32(data, new_offset)?;
                    lat = f32::from_bits(val) as f64;
                    offset = new_offset + 4;
                } else {
                    offset = skip_field(data, new_offset, wire_type)?;
                }
            }
            2 => {
                // longitude (float, 32-bit in Samtrafiken feed)
                if wire_type == 5 {
                    let val = read_fixed32(data, new_offset)?;
                    lon = f32::from_bits(val) as f64;
                    offset = new_offset + 4;
                } else {
                    offset = skip_field(data, new_offset, wire_type)?;
                }
            }
            3 => {
                // bearing (float, 32-bit, field 3 in Samtrafiken feed)
                if wire_type == 5 {
                    let val = read_fixed32(data, new_offset)?;
                    bearing = f32::from_bits(val);
                    offset = new_offset + 4;
                } else {
                    offset = skip_field(data, new_offset, wire_type)?;
                }
            }
            5 => {
                // speed (float, 32-bit, field 5 in Samtrafiken feed)
                if wire_type == 5 {
                    let val = read_fixed32(data, new_offset)?;
                    speed = f32::from_bits(val);
                    offset = new_offset + 4;
                } else {
                    offset = skip_field(data, new_offset, wire_type)?;
                }
            }
            _ => {
                offset = skip_field(data, new_offset, wire_type)?;
            }
        }
    }

    Ok((lat, lon, speed, bearing))
}

fn read_varint(data: &[u8], offset: usize) -> Result<(u64, usize), Box<dyn std::error::Error>> {
    let mut result = 0u64;
    let mut shift = 0u64;
    let mut off = offset;

    while off < data.len() {
        let b = data[off];
        result |= ((b & 0x7F) as u64) << shift;
        off += 1;
        if b & 0x80 == 0 {
            return Ok((result, off));
        }
        shift += 7;
        if shift >= 64 {
            return Err("varint too long".into());
        }
    }

    Err("unexpected end of data while reading varint".into())
}

fn read_fixed32(data: &[u8], offset: usize) -> Result<u32, Box<dyn std::error::Error>> {
    if offset + 4 > data.len() {
        return Err("unexpected end of data while reading fixed32".into());
    }

    let bytes = [
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ];
    Ok(u32::from_le_bytes(bytes))
}

fn skip_field(
    data: &[u8],
    offset: usize,
    wire_type: u32,
) -> Result<usize, Box<dyn std::error::Error>> {
    match wire_type {
        0 => {
            // varint
            let (_, new_offset) = read_varint(data, offset)?;
            Ok(new_offset)
        }
        1 => {
            // 64-bit
            Ok(offset + 8)
        }
        2 => {
            // length-delimited
            let (len, len_offset) = read_varint(data, offset)?;
            Ok(len_offset + len as usize)
        }
        5 => {
            // 32-bit
            Ok(offset + 4)
        }
        _ => {
            // Unknown wire type, try to skip
            // This shouldn't happen with valid protobuf data
            Err(format!("unknown wire type: {} at offset {}", wire_type, offset).into())
        }
    }
}
