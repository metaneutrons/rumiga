; SPDX-License-Identifier: GPL-3.0-only
; A hires picture with one half per field. The table switches LACE, LOF and,
; with SWITCH, the raster in BEAMCON0. The CPU polls the beam in between, so
; the trace shows every field length.
; interlace.py assembles this with ROM, SIZE, AGA and SWITCH.
COP	equ	$1000
PICTURE	equ	$10000
ROWS	equ	512
ROW	equ	80

	org	ROM
	dc.l	$4000,start

waitline macro
.w\@	move.l	4(a6),d0
	and.l	#$1ff00,d0
	cmp.l	#(\1)<<8,d0
	bne.s	.w\@
	endm

start	move.b	#3,$bfe201
	move.b	#2,$bfe001
	lea	$dff000,a6
	move.w	#$7fff,d0
	move.w	d0,$9a(a6)
	move.w	d0,$9c(a6)
	move.w	d0,$96(a6)
	lea	PICTURE,a0
	move.w	#ROWS*ROW/2-1,d1
	move.l	#$12345678,d2
	move.l	#$9e3779b9,d3
.fill	add.l	d3,d2
	rol.l	#5,d3
	eor.l	d2,d3
	move.w	d3,(a0)+
	dbf	d1,.fill
	lea	copper(pc),a0
	lea	COP,a1
	moveq	#(copend-copper)/4-1,d1
.copy	move.l	(a0)+,(a1)+
	dbf	d1,.copy
	move.l	#COP,$80(a6)
	move.w	d0,$88(a6)
	move.w	#$2c81,$8e(a6)
	move.w	#$f4c1,$90(a6)
	move.w	#$3c,$92(a6)
	move.w	#$d4,$94(a6)
	move.w	#ROW,$108(a6)
	move.w	#ROW,$10a(a6)
	move.w	#0,$102(a6)
	move.w	#0,$104(a6)
	ifne	AGA
	move.w	#$c00,$106(a6)
	move.w	#$11,$10c(a6)
	move.w	#0,$1fc(a6)
	endc
	move.w	#$fff,$182(a6)
	move.w	#$f80,$184(a6)
	move.w	#$08f,$186(a6)
	move.w	#$a200,$100(a6)
	waitline 4
	move.w	#$8380,$96(a6)
	lea	actions(pc),a2
	moveq	#0,d7

field	move.l	#PICTURE,d1
	move.w	4(a6),d0
	bmi.s	.long		; the long field shows the upper rows
	add.l	#ROW,d1
.long	move.l	d1,$e0(a6)
	add.l	#ROW*8,d1
	move.l	d1,$e4(a6)
.action	cmp.w	(a2),d7
	bne.s	.wait
	addq.l	#2,a2
	move.w	(a2)+,d0
	lea	(a6),a1
	add.w	d0,a1
	move.w	(a2)+,(a1)
	bra.s	.action
.wait	addq.w	#1,d7
	waitline 6
	waitline 4
	bra	field

actions	dc.w	2,$100,$a204
	dc.w	12,$100,$a200
	dc.w	17,$2a,0
	dc.w	20,$2a,$8000
	dc.w	23,$2a,0
	dc.w	26,$2a,$8000
	dc.w	28,$100,$a204
	ifne	SWITCH
	dc.w	40,$1dc,0
	dc.w	50,$100,$a200
	dc.w	56,$1dc,$20
	dc.w	60,$1dc,$800
	dc.w	66,$1dc,$820
	dc.w	70,$1dc,0
	dc.w	76,$100,$a204
	dc.w	84,$1dc,$20
	else
	dc.w	45,$100,$a200
	dc.w	52,$100,$a204
	endc
	dc.w	-1

copper	dc.w	$180,$004
	dc.w	$5001,$fffe,$180,$040
	dc.w	$a0a1,$fffe,$180,$400

	dc.w	$ffff,$fffe
copend
	dcb.b	SIZE-(*-ROM),0
