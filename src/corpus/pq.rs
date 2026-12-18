//! Parquet, as the corpora read it (`fsq`, `openalex`, `uspto`): chosen top-level columns,
//! one row group at a time, row groups spread over every core. Memory stays bounded whatever
//! the files' size.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use parquet::basic::Type as Physical;
use parquet::column::reader::get_typed_column_reader;
use parquet::data_type::{ByteArray, ByteArrayType, DataType, DoubleType, Int32Type};
use parquet::file::reader::{FileReader, RowGroupReader, SerializedFileReader};

use crate::util;

/// What a column holds, as Parquet stores it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// UTF-8 text (`BYTE_ARRAY`).
    Text,
    Double,
    /// `INT32`, dates included (days since 1970-01-01).
    Int,
}

impl Kind {
    fn physical(self) -> Physical {
        match self {
            Kind::Text => Physical::BYTE_ARRAY,
            Kind::Double => Physical::DOUBLE,
            Kind::Int => Physical::INT32,
        }
    }
}

/// Leaf column indices of `want` in a file's schema (top-level columns only), each checked
/// for its kind.
fn columns<R: parquet::file::reader::ChunkReader + 'static>(
    path: &Path,
    reader: &SerializedFileReader<R>,
    want: &[(&str, Kind)],
) -> Result<Vec<usize>> {
    let schema = reader.metadata().file_metadata().schema_descr();
    want.iter()
        .map(|&(name, kind)| {
            let i = (0..schema.num_columns())
                .find(|&i| schema.column(i).path().parts() == [name.to_string()])
                .with_context(|| format!("{}: no `{name}` column (layout changed?)", path.display()))?;
            let got = schema.column(i).physical_type();
            if got != kind.physical() {
                bail!("{}: `{name}` is {got}, not {} (layout changed?)", path.display(), kind.physical());
            }
            Ok(i)
        })
        .collect()
}

/// One column of a row group, a value or `None` per row.
fn read_column<T: DataType>(rg: &dyn RowGroupReader, col: usize, rows: usize) -> Result<Vec<Option<T::T>>> {
    let max_def = rg.metadata().column(col).column_descr().max_def_level();
    let mut reader = get_typed_column_reader::<T>(rg.get_column_reader(col)?);
    let mut out = Vec::with_capacity(rows);
    let (mut defs, mut vals) = (Vec::new(), Vec::new());
    while out.len() < rows {
        defs.clear();
        vals.clear();
        let want = rows - out.len();
        let (records, _, levels) = reader.read_records(want, (max_def > 0).then_some(&mut defs), None, &mut vals)?;
        if records == 0 {
            bail!("a column chunk holds {} of its row group's {rows} rows", out.len());
        }
        if max_def == 0 {
            out.extend(vals.drain(..).map(Some));
        } else {
            let mut v = vals.drain(..);
            for d in &defs[..levels] {
                out.push(if *d == max_def { v.next() } else { None });
            }
        }
    }
    Ok(out)
}

/// Call `f(file index, row group's first row in the file, columns)` for every row group of
/// every file. Row groups, not files, are the unit of work, spread over every core: files of
/// one set can range from 10 MB to 455 MB, so a file at a time left most cores idle at the
/// end. `wanted`, when given, decides from a row group's first column (the id) whether the
/// rest of it is read at all.
pub fn for_each_group(
    files: &[PathBuf],
    want: &[(&str, Kind)],
    wanted: Option<&(dyn Fn(&Group) -> bool + Sync)>,
    f: &(dyn Fn(usize, u64, &Group) -> Result<()> + Sync),
) -> Result<()> {
    let threads = std::thread::available_parallelism().map(usize::from).unwrap_or(4);
    let opened = util::par_map(files.iter().enumerate().collect(), threads, |(fi, path)| -> Result<_> {
        let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let reader = SerializedFileReader::new(PosFile(Arc::new(file)))
            .with_context(|| format!("{} is not Parquet", path.display()))?;
        let cols = columns(path, &reader, want)?;
        Ok((fi, path, reader, cols))
    });
    let opened: Vec<_> = opened.into_iter().collect::<Result<_>>()?;
    let mut units = Vec::new();
    for (k, (_, _, reader, _)) in opened.iter().enumerate() {
        let mut first = 0u64;
        for g in 0..reader.num_row_groups() {
            units.push((k, g, first));
            first += u64::try_from(reader.metadata().row_group(g).num_rows()).unwrap_or(0);
        }
    }
    let results = util::par_map(units, threads, |(k, g, first)| -> Result<()> {
        let (fi, path, reader, cols) = &opened[k];
        let rg = reader.get_row_group(g)?;
        let rows = usize::try_from(rg.metadata().num_rows()).unwrap_or(0);
        let mut group = Group { rows, cols: Vec::with_capacity(want.len()) };
        for (n, (&(_, kind), &c)) in want.iter().zip(cols).enumerate() {
            if n == 1 && wanted.is_some_and(|w| !w(&group)) {
                break;
            }
            group.cols.push(match kind {
                Kind::Text => Column::Strings(read_column::<ByteArrayType>(&*rg, c, rows)?),
                Kind::Double => Column::Doubles(read_column::<DoubleType>(&*rg, c, rows)?),
                Kind::Int => Column::Ints(read_column::<Int32Type>(&*rg, c, rows)?),
            });
        }
        f(*fi, first, &group).with_context(|| format!("{} row group {g}", path.display()))
    });
    results.into_iter().collect()
}

/// A file read by position (`pread`), so that row groups of one file can be read on several
/// threads at once: `File`'s own reader clones the handle, whose shared offset races.
struct PosFile(Arc<File>);

/// A reader at an offset of a [`PosFile`], keeping its own position.
struct PosRead {
    file: Arc<File>,
    at: u64,
}

impl std::io::Read for PosRead {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = std::os::unix::fs::FileExt::read_at(&*self.file, buf, self.at)?;
        self.at += n as u64;
        Ok(n)
    }
}

impl parquet::file::reader::Length for PosFile {
    fn len(&self) -> u64 {
        self.0.metadata().map(|m| m.len()).unwrap_or(0)
    }
}

impl parquet::file::reader::ChunkReader for PosFile {
    type T = std::io::BufReader<PosRead>;

    fn get_read(&self, start: u64) -> parquet::errors::Result<Self::T> {
        Ok(std::io::BufReader::new(PosRead { file: self.0.clone(), at: start }))
    }

    fn get_bytes(&self, start: u64, length: usize) -> parquet::errors::Result<bytes::Bytes> {
        let mut buf = vec![0u8; length];
        std::os::unix::fs::FileExt::read_exact_at(&*self.0, &mut buf, start)?;
        Ok(buf.into())
    }
}

/// The columns of one row group, in the order asked for.
pub struct Group {
    pub rows: usize,
    cols: Vec<Column>,
}

enum Column {
    Strings(Vec<Option<ByteArray>>),
    Doubles(Vec<Option<f64>>),
    Ints(Vec<Option<i32>>),
}

impl Group {
    /// Row `i` of text column `col`; `None` when null, not UTF-8 or not text.
    pub fn s(&self, col: usize, i: usize) -> Option<&str> {
        match &self.cols[col] {
            Column::Strings(v) => v[i].as_ref().and_then(|b| std::str::from_utf8(b.data()).ok()),
            _ => None,
        }
    }
    pub fn d(&self, col: usize, i: usize) -> Option<f64> {
        match &self.cols[col] {
            Column::Doubles(v) => v[i],
            _ => None,
        }
    }
    pub fn i(&self, col: usize, i: usize) -> Option<i32> {
        match &self.cols[col] {
            Column::Ints(v) => v[i],
            _ => None,
        }
    }
}
