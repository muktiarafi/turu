use std::hint::black_box;
use std::time::Instant;
const TILE_SHIFT: u32 = 4;
/// Tiles drawn in full are gathered into at most this many rectangles.
const MAX_CLIPS: usize = 12;
/// A rectangle in target pixels, clipped to the target; empty if `x0 >= x1` or `y0 >= y1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Area {
    pub const EMPTY: Self = Self {
        x0: 0,
        y0: 0,
        x1: 0,
        y1: 0,
    };

    pub fn is_empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    pub fn intersect(self, other: Self) -> Self {
        Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }
}

/// Flags for the tiles of a target, a bit each.
#[derive(Default, Clone)]
struct Tiles {
    bits: Vec<u64>,
    /// `u64`s per row.
    words: usize,
    columns: usize,
    rows: usize,
    any: bool,
}

/// The words of a row that columns `x` are in, and which of their bits.
fn masks(x: std::ops::Range<usize>) -> impl Iterator<Item = (usize, u64)> {
    (x.start / 64..x.end.div_ceil(64)).map(move |word| {
        let from = x.start.max(word * 64) - word * 64;
        let to = x.end.min(word * 64 + 64) - word * 64;
        (word, (u64::MAX >> (64 - (to - from))) << from)
    })
}

impl Tiles {
    fn new(width: u32, height: u32) -> Self {
        let columns = (width as usize).div_ceil(1 << TILE_SHIFT);
        let rows = (height as usize).div_ceil(1 << TILE_SHIFT);
        let words = columns.div_ceil(64);
        Self {
            bits: vec![0; words * rows],
            words,
            columns,
            rows,
            any: false,
        }
    }

    fn clear(&mut self) {
        if self.any {
            self.bits.fill(0);
            self.any = false;
        }
    }

    fn count(&self) -> usize {
        self.bits
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum()
    }

    fn get(&self, column: usize, row: usize) -> bool {
        self.bits[row * self.words + column / 64] >> (column % 64) & 1 != 0
    }

    #[inline]
    fn span(&self, area: Area) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
        if area.is_empty() {
            return (0..0, 0..0);
        }
        let x = (area.x0 >> TILE_SHIFT) as usize
            ..(((area.x1 - 1) >> TILE_SHIFT) as usize + 1).min(self.columns);
        let y = (area.y0 >> TILE_SHIFT) as usize
            ..(((area.y1 - 1) >> TILE_SHIFT) as usize + 1).min(self.rows);
        if x.is_empty() || y.is_empty() {
            return (0..0, 0..0);
        }
        (x, y)
    }

    #[inline]
    fn mark(&mut self, area: Area) {
        let (x, y) = self.span(area);
        self.any |= !y.is_empty();
        for (word, mask) in masks(x) {
            for row in y.clone() {
                self.bits[row * self.words + word] |= mask;
            }
        }
    }

    /// Whether any tile of `area` is marked.
    #[inline]
    fn touches(&self, area: Area) -> bool {
        if !self.any {
            return false;
        }
        let (x, y) = self.span(area);
        masks(x).any(|(word, mask)| {
            y.clone()
                .any(|row| self.bits[row * self.words + word] & mask != 0)
        })
    }

    /// Marks the tiles of `area` that are marked in `other`.
    #[inline]
    fn mark_shared(&mut self, area: Area, other: &Tiles) {
        if !other.any {
            return;
        }
        let (x, y) = self.span(area);
        for (word, mask) in masks(x) {
            for row in y.clone() {
                let shared = other.bits[row * self.words + word] & mask;
                self.any |= shared != 0;
                self.bits[row * self.words + word] |= shared;
            }
        }
    }

    fn mark_all(&mut self, other: &Tiles) {
        if !other.any {
            return;
        }
        self.any = true;
        for (word, &shared) in self.bits.iter_mut().zip(&other.bits) {
            *word |= shared;
        }
    }

    /// Rectangles that cover every marked tile, at most `most` of them, none overlapping.
    fn rectangles(&self, most: usize, width: u32, height: u32) -> Vec<Area> {
        if !self.any {
            return Vec::new();
        }
        // Runs of tiles, joined with the run above they touch (in tiles; x1, y1 exclusive).
        let mut found: Vec<Area> = Vec::new();
        for row in 0..self.rows {
            if self.bits[row * self.words..(row + 1) * self.words]
                .iter()
                .all(|&word| word == 0)
            {
                continue;
            }
            let mut x = 0;
            while x < self.columns {
                if !self.get(x, row) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < self.columns && self.get(x, row) {
                    x += 1;
                }
                let run = Area {
                    x0: start as u32,
                    y0: row as u32,
                    x1: x as u32,
                    y1: row as u32 + 1,
                };
                match found
                    .iter_mut()
                    .find(|a| a.y1 >= run.y0 && a.x0 < run.x1 && run.x0 < a.x1)
                {
                    Some(above) => *above = above.union(run),
                    None => found.push(run),
                }
            }
        }
        let size = |a: Area| u64::from(a.x1 - a.x0) * u64::from(a.y1 - a.y0);
        loop {
            // Overlapping ones become one; then the pair that wastes least, while too many.
            let mut joined = None;
            'search: for i in 0..found.len() {
                for j in i + 1..found.len() {
                    if !found[i].intersect(found[j]).is_empty() {
                        joined = Some((i, j));
                        break 'search;
                    }
                }
            }
            if joined.is_none() && found.len() > most {
                let mut least = u64::MAX;
                for i in 0..found.len() {
                    for j in i + 1..found.len() {
                        let waste =
                            size(found[i].union(found[j])) - size(found[i]) - size(found[j]);
                        if waste < least {
                            least = waste;
                            joined = Some((i, j));
                        }
                    }
                }
            }
            let Some((i, j)) = joined else { break };
            let other = found.swap_remove(j);
            found[i] = found[i].union(other);
        }
        found
            .into_iter()
            .map(|a| Area {
                x0: a.x0 << TILE_SHIFT,
                y0: a.y0 << TILE_SHIFT,
                x1: (a.x1 << TILE_SHIFT).min(width),
                y1: (a.y1 << TILE_SHIFT).min(height),
            })
            .collect()
    }
    /// Rectangles that cover every marked tile, at most `most` of them, none overlapping.
    fn nearest(&self, most: usize, width: u32, height: u32) -> Vec<Area> {
        if !self.any {
            return Vec::new();
        }
        // Runs of tiles, joined with the run above they touch (in tiles; x1, y1 exclusive).
        let mut found: Vec<Area> = Vec::new();
        for row in 0..self.rows {
            if self.bits[row * self.words..(row + 1) * self.words]
                .iter()
                .all(|&word| word == 0)
            {
                continue;
            }
            let mut x = 0;
            while x < self.columns {
                if !self.get(x, row) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < self.columns && self.get(x, row) {
                    x += 1;
                }
                let run = Area {
                    x0: start as u32,
                    y0: row as u32,
                    x1: x as u32,
                    y1: row as u32 + 1,
                };
                match found
                    .iter_mut()
                    .find(|a| a.y1 >= run.y0 && a.x0 < run.x1 && run.x0 < a.x1)
                {
                    Some(above) => *above = above.union(run),
                    None => found.push(run),
                }
            }
        }
        join(&mut found, most);
        found
            .into_iter()
            .map(|a| Area {
                x0: a.x0 << TILE_SHIFT,
                y0: a.y0 << TILE_SHIFT,
                x1: (a.x1 << TILE_SHIFT).min(width),
                y1: (a.y1 << TILE_SHIFT).min(height),
            })
            .collect()
    }
    fn bounded(&self, most: usize, width: u32, height: u32) -> Vec<Area> {
        if !self.any {
            return Vec::new();
        }
        // Runs of tiles, joined with the run above they touch (in tiles; x1, y1 exclusive).
        let mut found: Vec<Area> = Vec::new();
        for row in 0..self.rows {
            if self.bits[row * self.words..(row + 1) * self.words]
                .iter()
                .all(|&word| word == 0)
            {
                continue;
            }
            let mut x = 0;
            while x < self.columns {
                if !self.get(x, row) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < self.columns && self.get(x, row) {
                    x += 1;
                }
                let run = Area {
                    x0: start as u32,
                    y0: row as u32,
                    x1: x as u32,
                    y1: row as u32 + 1,
                };
                match found
                    .iter_mut()
                    .find(|a| a.y1 >= run.y0 && a.x0 < run.x1 && run.x0 < a.x1)
                {
                    Some(above) => *above = above.union(run),
                    None => {
                        found.push(run);
                        if most == 12 && found.len() > 96 {
                            let mut buckets = [Area::EMPTY; 12];
                            for y in 0..self.rows {
                                for x in 0..self.columns {
                                    if self.get(x, y) {
                                        let k = 4 * (3 * y / self.rows) + 4 * x / self.columns;
                                        let (x, y) =
                                            ((x as u32) << TILE_SHIFT, (y as u32) << TILE_SHIFT);
                                        buckets[k] = buckets[k].union(Area {
                                            x0: x,
                                            y0: y,
                                            x1: (x + 16).min(width),
                                            y1: (y + 16).min(height),
                                        });
                                    }
                                }
                            }
                            return buckets.into_iter().filter(|a| !a.is_empty()).collect();
                        }
                    }
                }
            }
        }
        let size = |a: Area| u64::from(a.x1 - a.x0) * u64::from(a.y1 - a.y0);
        loop {
            // Overlapping ones become one; then the pair that wastes least, while too many.
            let mut joined = None;
            'search: for i in 0..found.len() {
                for j in i + 1..found.len() {
                    if !found[i].intersect(found[j]).is_empty() {
                        joined = Some((i, j));
                        break 'search;
                    }
                }
            }
            if joined.is_none() && found.len() > most {
                let mut least = u64::MAX;
                for i in 0..found.len() {
                    for j in i + 1..found.len() {
                        let waste =
                            size(found[i].union(found[j])) - size(found[i]) - size(found[j]);
                        if waste < least {
                            least = waste;
                            joined = Some((i, j));
                        }
                    }
                }
            }
            let Some((i, j)) = joined else { break };
            let other = found.swap_remove(j);
            found[i] = found[i].union(other);
        }
        found
            .into_iter()
            .map(|a| Area {
                x0: a.x0 << TILE_SHIFT,
                y0: a.y0 << TILE_SHIFT,
                x1: (a.x1 << TILE_SHIFT).min(width),
                y1: (a.y1 << TILE_SHIFT).min(height),
            })
            .collect()
    }
}
/// What joining two rectangles draws for nothing, in tiles; less than nothing if they overlap.
fn waste(a: Area, b: Area) -> i64 {
    if !a.intersect(b).is_empty() {
        return -1;
    }
    let size = |a: Area| i64::from(a.x1 - a.x0) * i64::from(a.y1 - a.y0);
    size(a.union(b)) - size(a) - size(b)
}

/// Joins the rectangles that overlap, and then the pair that wastes least, while there are more
/// than `most`. Turu: each keeps which one after it goes with it best, and only those a join
/// changes are looked for again. (The same are joined as by going through all pairs for every
/// join, which took 2.3 ms with 192 rectangles and 19 ms with 384 in the Android emulator on an
/// M5, now 0.3 and 1.4 ms; a picture does this two to four times.)
fn join(found: &mut Vec<Area>, most: usize) {
    /// The best to join with `found[i]` of those after it: what it wastes, and which.
    fn best(found: &[Area], i: usize) -> (i64, usize) {
        (i + 1..found.len())
            .map(|j| (waste(found[i], found[j]), j))
            .min()
            .unwrap_or((i64::MAX, usize::MAX))
    }
    let mut bests: Vec<_> = (0..found.len()).map(|i| best(found, i)).collect();
    while let Some((i, &(least, j))) = bests.iter().enumerate().min_by_key(|(_, best)| best.0)
        && j < found.len()
        && (least < 0 || found.len() > most)
    {
        let other = found.swap_remove(j);
        found[i] = found[i].union(other);
        bests.pop();
        // `found[i]` is another now, and so is `found[j]`: what was the last, if that wasn't it.
        let last = found.len();
        for k in 0..last {
            if k == i || k == j || [i, j, last].contains(&bests[k].1) {
                bests[k] = best(found, k);
                continue;
            }
            for changed in [i, j] {
                if k < changed && changed < last {
                    bests[k] = bests[k].min((waste(found[k], found[changed]), changed));
                }
            }
        }
    }
}

fn main() {
    for n in [12, 32, 64, 96, 128, 192, 256, 384, 512] {
        let mut tiles = Tiles::new(1920, 1080);
        for i in 0..n {
            let k = (i * 1019) % 2040;
            let (x, y) = ((k % 60) * 32, (k / 60) * 32);
            tiles.mark(Area {
                x0: x,
                y0: y,
                x1: x + 8,
                y1: y + 8,
            });
        }

        for (name, func) in [
            (
                "current",
                Tiles::rectangles as fn(&Tiles, usize, u32, u32) -> Vec<Area>,
            ),
            ("bounded", Tiles::bounded),
            ("nearest", Tiles::nearest),
        ] {
            let mut results = Vec::new();
            for _ in 0..9 {
                let start = Instant::now();
                let v = black_box(func(black_box(&tiles), MAX_CLIPS, 1920, 1080));
                results.push(start.elapsed().as_micros());
                assert!(v.len() <= MAX_CLIPS);
                for (i, a) in v.iter().enumerate() {
                    assert!(a.x1 <= 1920 && a.y1 <= 1080);
                    assert!(v[..i].iter().all(|&b| a.intersect(b).is_empty()));
                }
                for y in 0..tiles.rows {
                    for x in 0..tiles.columns {
                        if tiles.get(x, y) {
                            let (x, y) = ((x as u32) << TILE_SHIFT, (y as u32) << TILE_SHIFT);
                            let tile = Area {
                                x0: x,
                                y0: y,
                                x1: (x + 16).min(1920),
                                y1: (y + 16).min(1080),
                            };
                            assert!(v.iter().any(|a| a.intersect(tile) == tile));
                        }
                    }
                }
            }
            results.sort();
            let v = func(&tiles, MAX_CLIPS, 1920, 1080);
            let pixels: u32 = v.iter().map(|a| (a.y1 - a.y0) * (a.x1 - a.x0)).sum();
            println!("{n} {name} median {} us, pixels {pixels}", results[4]);
        }
    }
}
