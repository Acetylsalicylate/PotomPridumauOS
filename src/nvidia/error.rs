pub enum NvidiaError {
    DeviceNotFound,
    InvalidBar0,
    InvalidBar1,
    MmioMappingFailed,
    InvalidRegister,
    DeviceNotResponding,
    UnsupportedChipset,
    Timeout,
}