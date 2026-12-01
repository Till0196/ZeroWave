// Copyright 2026 Till0196
// SPDX-License-Identifier: Apache-2.0

//! wgpu-hal の D3D12 とやりとりする。wgpu-hal の COM のインターフェースは wgpu-hal が使う版の windows
//! （`windows_hal`）の型なので、相手の版の `IUnknown` として借り、`QueryInterface` で取り出し直す。

use wgpu::hal::api::Dx12;
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Device};
use windows::core::Interface as _;
use windows_hal::core::Interface as _;

/// wgpu-hal の型から、ここの windows の型へ。
pub fn ours<From: windows_hal::core::Interface, To: windows::core::Interface>(from: &From) -> To {
    let raw = from.as_raw();
    // SAFETY: `from` が参照を持っている COM のポインター。借りるのは `from` を借りている間だけ。
    let unknown = unsafe { windows::core::IUnknown::from_raw_borrowed(&raw) };
    unknown
        .and_then(|unknown| unknown.cast().ok())
        .expect("同じインターフェース")
}

/// ここの windows の型から、wgpu-hal の型へ。
pub fn theirs<From: windows::core::Interface, To: windows_hal::core::Interface>(from: &From) -> To {
    let raw = from.as_raw();
    // SAFETY: `from` が参照を持っている COM のポインター。借りるのは `from` を借りている間だけ。
    let unknown = unsafe { windows_hal::core::IUnknown::from_raw_borrowed(&raw) };
    unknown
        .and_then(|unknown| unknown.cast().ok())
        .expect("同じインターフェース")
}

/// D3D12 で開いたデバイスなら、その生のデバイス（参照カウントを一つ足して持つ）。
pub fn device(device: &wgpu::Device) -> Option<ID3D12Device> {
    // SAFETY: as_hal の間だけ借り、参照カウントを増やしたコピーだけを持ち出す。
    unsafe { device.as_hal::<Dx12>().map(|hal| ours(hal.raw_device())) }
}

/// D3D12 のキューなら、その生のキュー（参照カウントを一つ足して持つ）。
pub fn queue(queue: &wgpu::Queue) -> Option<ID3D12CommandQueue> {
    // SAFETY: as_hal の間だけ借り、参照カウントを増やしたコピーだけを持ち出す。
    unsafe { queue.as_hal::<Dx12>().map(|hal| ours(hal.as_raw())) }
}
