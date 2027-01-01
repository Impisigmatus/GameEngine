use serde::{Deserialize, Serialize};

use super::{
    MATERIAL_CHUNK_SIZE as SIZE, MATERIAL_SIDE, MaterialChunk, MaterialError, MaterialGrid, inside,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChunkDocument {
    version: u32,
    map_revision: u32,
    catalog_revision: u32,
    seed: u32,
    tick: u64,
    x: usize,
    y: usize,
    cells: Vec<(usize, u8)>,
}

impl MaterialGrid {
    /// Encode a loaded chunk as a sparse diff from the empty v1 base map.
    pub fn save_chunk(
        &self,
        chunk: MaterialChunk,
        map_revision: u32,
    ) -> Result<Vec<u8>, MaterialError> {
        let index = chunk.index().ok_or(MaterialError::Chunk)?;
        if self.chunks[index].is_none() || map_revision == 0 {
            return Err(MaterialError::Chunk);
        }
        let cells = positions(chunk)
            .enumerate()
            .filter_map(|(offset, (x, y))| {
                let id = self.cells[y * MATERIAL_SIDE + x];
                (id != 0).then_some((offset, id))
            })
            .collect();
        serde_json::to_vec(&ChunkDocument {
            version: 1,
            map_revision,
            catalog_revision: self.catalog.revision(),
            seed: self.seed,
            tick: self.tick,
            x: chunk.x,
            y: chunk.y,
            cells,
        })
        .map_err(|error| MaterialError::Document("material chunk".into(), error.to_string()))
    }

    /// Remove a chunk after its diff has been persisted by the caller.
    pub fn unload_chunk(&mut self, chunk: MaterialChunk) -> Result<(), MaterialError> {
        let index = chunk.index().ok_or(MaterialError::Chunk)?;
        if self.chunks[index].take().is_none() {
            return Err(MaterialError::Chunk);
        }
        for (x, y) in positions(chunk) {
            self.cells[y * MATERIAL_SIDE + x] = 0;
        }
        self.wake(index);
        Ok(())
    }

    /// Restore a saved chunk without changing the running world's tick.
    pub fn load_chunk(
        &mut self,
        chunk: MaterialChunk,
        map_revision: u32,
        bytes: &[u8],
    ) -> Result<(), MaterialError> {
        let index = chunk.index().ok_or(MaterialError::Chunk)?;
        let document = self.decode_chunk(chunk, map_revision, bytes)?;
        if self.chunks[index].is_some() || document.tick > self.tick {
            return Err(MaterialError::Chunk);
        }
        self.install_chunk(chunk, index, document);
        Ok(())
    }

    /// Restore a complete checkpoint saved at one tick. Validation is atomic.
    pub fn restore_checkpoint(
        &mut self,
        map_revision: u32,
        chunks: &[(MaterialChunk, Vec<u8>)],
    ) -> Result<(), MaterialError> {
        if chunks.len() != super::CHUNKS {
            return Err(MaterialError::Chunk);
        }
        let mut seen = [false; super::CHUNKS];
        let mut decoded = Vec::with_capacity(chunks.len());
        let mut tick = None;
        for (chunk, bytes) in chunks {
            let index = chunk.index().ok_or(MaterialError::Chunk)?;
            let document = self.decode_chunk(*chunk, map_revision, bytes)?;
            if std::mem::replace(&mut seen[index], true)
                || tick.is_some_and(|tick| tick != document.tick)
            {
                return Err(MaterialError::Chunk);
            }
            tick = Some(document.tick);
            decoded.push((*chunk, index, document));
        }
        self.tick = tick.ok_or(MaterialError::Chunk)?;
        for (chunk, index, document) in decoded {
            self.install_chunk(chunk, index, document);
        }
        Ok(())
    }

    fn decode_chunk(
        &self,
        chunk: MaterialChunk,
        map_revision: u32,
        bytes: &[u8],
    ) -> Result<ChunkDocument, MaterialError> {
        if bytes.len() > SIZE * SIZE * 16 || map_revision == 0 {
            return Err(MaterialError::Chunk);
        }
        let document: ChunkDocument =
            serde_json::from_slice(bytes).map_err(|_| MaterialError::Chunk)?;
        if document.version != 1
            || document.map_revision != map_revision
            || document.catalog_revision != self.catalog.revision()
            || document.seed != self.seed
            || (document.x, document.y) != (chunk.x, chunk.y)
        {
            return Err(MaterialError::Chunk);
        }
        let mut last = None;
        for &(offset, id) in &document.cells {
            let x = chunk.x * SIZE + offset % SIZE;
            let y = chunk.y * SIZE + offset / SIZE;
            if offset >= SIZE * SIZE
                || last.is_some_and(|last| offset <= last)
                || !inside(x, y)
                || id == 0
                || !self.catalog.contains(id)
            {
                return Err(MaterialError::Chunk);
            }
            last = Some(offset);
        }
        Ok(document)
    }

    fn install_chunk(&mut self, chunk: MaterialChunk, index: usize, document: ChunkDocument) {
        for (x, y) in positions(chunk) {
            self.cells[y * MATERIAL_SIDE + x] = 0;
        }
        for (offset, id) in document.cells {
            let x = chunk.x * SIZE + offset % SIZE;
            let y = chunk.y * SIZE + offset / SIZE;
            self.cells[y * MATERIAL_SIDE + x] = id;
        }
        self.chunks[index] = Some(0);
        self.wake(index);
    }
}

fn positions(chunk: MaterialChunk) -> impl Iterator<Item = (usize, usize)> {
    (0..SIZE * SIZE).map(move |offset| {
        (
            chunk.x * SIZE + offset % SIZE,
            chunk.y * SIZE + offset / SIZE,
        )
    })
}
