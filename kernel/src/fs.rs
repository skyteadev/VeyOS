const MAX_FILES: usize = 16;
const MAX_NAME_LEN: usize = 32;
const MAX_FILE_SIZE: usize = 1024;

#[derive(Clone, Copy)]
struct FileEntry {
    used: bool,
    name_len: usize,
    name: [u8; MAX_NAME_LEN],
    len: usize,
    data: [u8; MAX_FILE_SIZE],
}

#[derive(Clone, Copy)]
pub struct FileInfo {
    pub name_len: usize,
    pub name: [u8; MAX_NAME_LEN],
    pub len: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FsError {
    InvalidName,
    NameTooLong,
    FileTooLarge,
    NotFound,
    NoSpace,
}

static EMPTY_FILE: FileEntry = FileEntry {
    used: false,
    name_len: 0,
    name: [0; MAX_NAME_LEN],
    len: 0,
    data: [0; MAX_FILE_SIZE],
};

static mut FILES: [FileEntry; MAX_FILES] = [EMPTY_FILE; MAX_FILES];
static mut INITIALIZED: bool = false;

pub fn init(driver_info: &crate::boot_info::BootDriverInfo) {
    unsafe {
        if INITIALIZED {
            return;
        }
        INITIALIZED = true;
    }

    let _ = write(
        b"readme.txt",
        b"VeyOS ramfs is online.\nFiles live in RAM for now.\n",
    );

    if driver_info.base != 0
        && driver_info.length > 0
        && (driver_info.length as usize) <= MAX_FILE_SIZE
    {
        unsafe {
            let data = core::slice::from_raw_parts(
                driver_info.base as *const u8,
                driver_info.length as usize,
            );
            let _ = write(b"demo.adrv", data);
        }
    }
}

pub fn is_initialized() -> bool {
    unsafe { INITIALIZED }
}

pub fn file_count() -> usize {
    unsafe { FILES.iter().filter(|f| f.used).count() }
}

pub fn for_each(mut f: impl FnMut(FileInfo)) {
    unsafe {
        for file in FILES.iter() {
            if file.used {
                f(FileInfo {
                    name_len: file.name_len,
                    name: file.name,
                    len: file.len,
                });
            }
        }
    }
}

pub fn read(name: &[u8]) -> Result<&'static [u8], FsError> {
    let (clean, clean_len) = normalize_name(name)?;
    unsafe {
        match find_index(&clean, clean_len) {
            Some(index) => Ok(&FILES[index].data[..FILES[index].len]),
            None => Err(FsError::NotFound),
        }
    }
}

pub fn touch(name: &[u8]) -> Result<(), FsError> {
    write(name, b"")
}

pub fn remove(name: &[u8]) -> Result<(), FsError> {
    let (clean, clean_len) = normalize_name(name)?;
    unsafe {
        match find_index(&clean, clean_len) {
            Some(index) => {
                FILES[index] = EMPTY_FILE;
                Ok(())
            }
            None => Err(FsError::NotFound),
        }
    }
}

pub fn write(name: &[u8], data: &[u8]) -> Result<(), FsError> {
    if data.len() > MAX_FILE_SIZE {
        return Err(FsError::FileTooLarge);
    }

    let (clean, clean_len) = normalize_name(name)?;
    unsafe {
        let index = match find_index(&clean, clean_len) {
            Some(index) => index,
            None => find_free_index().ok_or(FsError::NoSpace)?,
        };

        FILES[index].used = true;
        FILES[index].name_len = clean_len;
        FILES[index].name = clean;
        FILES[index].len = data.len();
        FILES[index].data = [0; MAX_FILE_SIZE];
        FILES[index].data[..data.len()].copy_from_slice(data);
    }

    Ok(())
}

fn normalize_name(name: &[u8]) -> Result<([u8; MAX_NAME_LEN], usize), FsError> {
    let mut start = 0usize;
    while start < name.len() && (name[start] == b' ' || name[start] == b'/') {
        start += 1;
    }

    let mut end = name.len();
    while end > start && name[end - 1] == b' ' {
        end -= 1;
    }

    if start >= end {
        return Err(FsError::InvalidName);
    }

    let len = end - start;
    if len > MAX_NAME_LEN {
        return Err(FsError::NameTooLong);
    }

    let mut out = [0u8; MAX_NAME_LEN];
    for (i, slot) in out.iter_mut().take(len).enumerate() {
        let ch = name[start + i];
        if ch == b'/' || ch == b'\\' || !(0x21..=0x7E).contains(&ch) {
            return Err(FsError::InvalidName);
        }
        *slot = ch;
    }

    Ok((out, len))
}

unsafe fn find_index(name: &[u8; MAX_NAME_LEN], name_len: usize) -> Option<usize> {
    FILES
        .iter()
        .position(|f| f.used && f.name_len == name_len && names_equal(&f.name, name, name_len))
}

unsafe fn find_free_index() -> Option<usize> {
    FILES.iter().position(|f| !f.used)
}

fn names_equal(a: &[u8; MAX_NAME_LEN], b: &[u8; MAX_NAME_LEN], len: usize) -> bool {
    for i in 0..len {
        if a[i] != b[i] {
            return false;
        }
    }
    true
}
