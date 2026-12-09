/* SPDX-License-Identifier: MIT */
#ifndef RUXN_VDEC_PROTO_H
#define RUXN_VDEC_PROTO_H

#include <stdint.h>

#define VDEC_MAGIC 0x43454456u /* 'VDEC' */

enum vdec_codec {
	VDEC_CODEC_H264 = 1,
	VDEC_CODEC_HEVC = 2,
};

enum vdec_cmd {
	VDEC_CMD_OPEN = 1,
	VDEC_CMD_DECODE = 2,
	VDEC_CMD_FLUSH = 3,
	VDEC_CMD_CLOSE = 4,

	VDEC_RSP_OK = 0x81,
	VDEC_RSP_FRAME = 0x82,
	VDEC_RSP_DONE = 0x83,
	VDEC_RSP_ERR = 0x84,
};

struct vdec_msg_hdr {
	uint32_t magic;
	uint32_t cmd;
	uint32_t session_id;
	uint32_t payload_len;
	uint32_t pts_lo;
	uint32_t pts_hi;
	uint32_t w;
	uint32_t h;
	uint32_t extra;
};

#endif
