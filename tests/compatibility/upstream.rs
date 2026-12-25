// Derived from rcheevos test/hash/hash_data.c (fill_image, generate_generic_file).
//
// MIT License
// Copyright (c) 2018 RetroAchievements.org
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

pub(super) fn generic_file(size: u32) -> Vec<u8> {
    let mut remaining = size as usize;
    let mut image = vec![0; remaining];
    let mut seed = size ^ (size >> 8) ^ size.wrapping_sub(1).wrapping_mul(25387);
    let mut pos = 0;

    while remaining != 0 {
        let byte = (seed >> 16) as u8;
        let (count, value) = match seed as u8 {
            0 => (
                (((seed >> 8) as usize & 0x3f) & !(remaining & 0xf)).max(1),
                0,
            ),
            1 => (((seed >> 8) as usize & 7) + 1, byte),
            n @ 2..=7 => (
                ((seed >> 8) as usize & 3) + 1,
                byte ^ [0xff, 0xa5, 0xc3, 0x96, 0x78, 0x78][usize::from(n - 2)],
            ),
            _ => (1, ((seed >> 8) ^ (seed >> 16)) as u8),
        };

        let written = count.min(remaining);
        image[pos..pos + written].fill(value);
        pos += written;
        remaining -= written;
        seed = seed.wrapping_mul(0x41c64e6d).wrapping_add(12345) & 0x7fff_ffff;
    }

    image
}
