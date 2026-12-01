// Copyright 2026 Till0196
// SPDX-License-Identifier: Apache-2.0

//! wgpu-hal の D3D12 とやりとりする。wgpu-hal の COM のインターフェースは wgpu-hal が使う版の windows
//! （`windows_hal`）の型なので、ここの windows の同じインターフェースへ参照ごと渡し替える。

use wgpu::hal::api::Dx12;
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Device};

/// wgpu-hal の型から、ここの windows の型へ。参照カウントはそのまま渡す。
pub fn ours<From: windows_hal::core::Interface, To: windows::core::Interface>(from: From) -> To {
    assert_eq!(From::IID.to_u128(), To::IID.to_u128());
    // SAFETY: 同じ IID の、参照を一つ持ったポインター。
    unsafe { To::from_raw(from.into_raw()) }
}

/// ここの windows の型から、wgpu-hal の型へ。参照カウントはそのまま渡す。
pub fn theirs<From: windows::core::Interface, To: windows_hal::core::Interface>(from: From) -> To {
    assert_eq!(From::IID.to_u128(), To::IID.to_u128());
    // SAFETY: 同じ IID の、参照を一つ持ったポインター。
    unsafe { To::from_raw(from.into_raw()) }
}

/// D3D12 で開いたデバイスなら、その生のデバイス（参照カウントを一つ足して持つ）。
pub fn device(device: &wgpu::Device) -> Option<ID3D12Device> {
    // SAFETY: as_hal の間だけ借り、参照カウントを増やしたコピーだけを持ち出す。
    unsafe {
        device
            .as_hal::<Dx12>()
            .map(|hal| ours(hal.raw_device().clone()))
    }
}

/// D3D12 のキューなら、その生のキュー（参照カウントを一つ足して持つ）。
pub fn queue(queue: &wgpu::Queue) -> Option<ID3D12CommandQueue> {
    // SAFETY: as_hal の間だけ借り、参照カウントを増やしたコピーだけを持ち出す。
    unsafe { queue.as_hal::<Dx12>().map(|hal| ours(hal.as_raw().clone())) }
}
