# Ansible: Oracle RAC 19c, 2 node, ASM, cài silent

Playbook cài Oracle Grid Infrastructure và Oracle Database 19c dạng RAC 2 node trên **Oracle Linux 8 / RHEL 8**.
Storage dùng **ASM** (disk dùng chung được map bằng udev). Mọi bước cài đặt chạy **silent bằng response file**:

| Bước | Công cụ | Response file |
|---|---|---|
| Cài Grid Infrastructure | `gridSetup.sh -silent` | `roles/grid_install/templates/gridsetup.rsp.j2` |
| Config tools của Grid | `gridSetup.sh -executeConfigTools` | (dùng lại gridsetup.rsp) |
| Tạo disk group DATA, FRA | `asmca -silent -createDiskGroup` | |
| Cài Database software | `runInstaller -silent` | `roles/db_install/templates/db_install.rsp.j2` |
| Tạo database RAC (CDB + PDB) | `dbca -silent -createDatabase` | `roles/dbca/templates/dbca.rsp.j2` |

## Mô hình

```
             rac-scan (3 IP trên DNS, hoặc 1 IP trong /etc/hosts)
                 │
   ┌─────────────┴─────────────┐
  rac1                        rac2
  public  192.168.56.11       public  192.168.56.12
  vip     192.168.56.21       vip     192.168.56.22
  private 10.10.10.11 ─────── private 10.10.10.12   (interconnect + ASM)
   └──────── shared disks: CRS1-3, DATA1, FRA1 ────────┘
```

## Yêu cầu

- 2 máy Oracle Linux 8 (hoặc RHEL 8). Mỗi máy >= 8GB RAM, swap, khoảng 100GB cho `/u01`.
- 2 card mạng giống tên trên cả 2 node (public và private).
- Disk dùng chung cho cả 2 node. VMware cần `disk.EnableUUID=TRUE` để udev đọc được serial.
- IP cho VIP và SCAN chưa dùng. SCAN nên khai báo trên DNS (3 IP).
- Bộ cài (tải từ edelivery.oracle.com / My Oracle Support), đặt vào thư mục `media/`:
  - `LINUX.X64_193000_grid_home.zip`
  - `LINUX.X64_193000_db_home.zip`
  - Tuỳ chọn: OPatch mới (`p6880880_190000_Linux-x86-64.zip`) và Release Update.
- Máy điều khiển có `ansible` (bao gồm `ansible.posix`, `community.general`). Nếu chỉ có `ansible-core` thì chạy `ansible-galaxy collection install -r requirements.yml`.

## Cấu trúc

| Đường dẫn | Nội dung |
|---|---|
| `inventory/hosts.yml` | 2 node: IP public, private, VIP |
| `group_vars/all.yml` | Mạng, SCAN, đường dẫn, ASM disk, disk group, thông số DB, mật khẩu |
| `site.yml` | Playbook chính, chạy lần lượt các bước bên dưới |
| `roles/os_prep` | Hostname, `/etc/hosts`, gói, user/group, sysctl, limits, chrony, tắt firewalld/avahi/THP, SELinux, thư mục |
| `roles/ssh_equivalence` | SSH không mật khẩu giữa 2 node cho `grid` và `oracle`, wrapper `scp -T` |
| `roles/asm_disks` | Lấy `ID_SERIAL`/WWID của disk, cấu hình multipath (tuỳ chọn), ghi udev rule thành `/dev/oracleasm/disks/<NAME>` |
| `roles/grid_install` | Giải nén Grid, cvuqdisk, cluvfy, `gridSetup.sh -silent` |
| `roles/grid_root` | `orainstRoot.sh`, `root.sh`: lần lượt node 1 rồi node 2 |
| `roles/grid_config` | `-executeConfigTools`, tạo disk group bằng `asmca` |
| `roles/db_install` | Giải nén DB, `runInstaller -silent` (software only, cả 2 node) |
| `roles/db_root` | `root.sh` của DB home, lần lượt từng node |
| `roles/dbca` | `dbca -silent -createDatabase` |

## Cách dùng

1. Sửa `inventory/hosts.yml`: IP của 2 node.
2. Sửa `group_vars/all.yml`:
   - `public_interface`, `private_interface`, `public_subnet`, `private_subnet`
   - `scan_name`, `scan_ips`, `scan_in_etc_hosts`
   - `asm_disks`: tên và đường dẫn disk trên node 1 (hoặc `serial`)
   - `asm_crs_diskgroup`, `asm_extra_diskgroups`
   - `db_name`, `db_pdb_name`, `db_total_memory_mb`
   - Các mật khẩu `CHANGE_ME`, nên mã hoá:
     ```bash
     ansible-vault encrypt_string 'Oracle_123' --name 'db_sys_password'
     ```
3. Copy bộ cài vào `media/`.
4. Chạy:
   ```bash
   cd oracle-rac
   ansible rac -m ping
   ansible-playbook site.yml                  # thêm --ask-vault-pass nếu dùng vault
   ```
   Có thể chạy lại khi bị lỗi giữa chừng. Mỗi bước đều kiểm tra trạng thái trước khi chạy: Grid/DB đã có trong oraInventory, `root.sh` đã chạy, disk group hoặc database đã tồn tại.

Tổng thời gian khoảng 1,5 đến 3 giờ, tuỳ phần cứng.

## SAN có multipath

Mặc định udev rule match thẳng các thiết bị `sdX`/`vdX`/`nvmeX` theo `ID_SERIAL`. Cách này phù hợp với VM và disk chỉ có một đường.
Với LUN trên SAN có nhiều đường, mỗi LUN hiện thành nhiều `sdX`. Khi đó phải bật multipath để ASM ghi qua device `dm-multipath`:

```yaml
asm_use_multipath: true
asm_multipath_manage_conf: true    # Ansible ghi /etc/multipath.conf
asm_multipath_min_paths: 2         # lab 1 đường thì đặt 1
asm_disks:
  - { name: CRS1, device: /dev/sdb }                       # một đường bất kỳ của LUN
  - { name: DATA1, device: /dev/mapper/mpathc }            # hoặc map multipath có sẵn
  - { name: FRA1, serial: 3600a0980383030523424457a4a695a43 }  # hoặc khai báo thẳng WWID
```

Khi bật multipath, playbook sẽ:
1. Cài `device-mapper-multipath`.
2. Ghi `/etc/multipath.conf`: chỉ multipath các WWID của ASM (blacklist mọi WWID khác), đặt alias `asm_<tên>`. Có thể chèn thêm cấu hình theo khuyến nghị của hãng SAN qua `asm_multipath_extra_conf`.
3. Kiểm tra trên **cả 2 node** rằng mỗi LUN có map multipath với ít nhất `asm_multipath_min_paths` đường `active ready running`.
4. Ghi udev rule match `KERNEL=="dm-*", ENV{DM_UUID}=="mpath-<WWID>"`. ASM chỉ thấy device multipath, không thấy các đường `sdX` bên dưới.

> Nếu máy đã dùng multipath cho các LUN khác (ví dụ boot from SAN), hãy đặt `asm_multipath_manage_conf: false` và tự thêm các LUN ASM vào `multipath.conf` hiện có. Nếu để Ansible ghi đè file, blacklist sẽ loại bỏ multipath của các LUN đó.

## Kiểm tra sau khi cài

```bash
su - grid   -c "crsctl stat res -t"
su - grid   -c "asmcmd lsdg"
multipath -ll                            # khi asm_use_multipath: true
ls -l /dev/oracleasm/disks/
su - oracle -c "srvctl status database -db ORCL -verbose"
su - oracle -c "sqlplus / as sysdba"     # SQL> select inst_id, instance_name, status from gv\$instance;
```

## Lưu ý

- **OL8 và bộ cài 19.3 gốc:** playbook tự đặt `CV_ASSUME_DISTID=OL7` và thay tạm `/usr/bin/scp` bằng wrapper `scp -T` (lỗi INS-06006, Doc ID 2555697.1). Wrapper được gỡ ở cuối playbook. Oracle khuyến nghị dùng RU >= 19.7 trên OL8: khai báo `opatch_zip`, `ru_zip`, `ru_patch_id`, playbook sẽ cài bằng `-applyRU`.
- `asm_wipe_disks: true` sẽ **xoá 100MB đầu** của mọi disk ASM trước khi cài Grid. Chỉ bật khi chắc chắn disk không chứa dữ liệu.
- Disk group CRS mặc định là NORMAL với 3 disk. Nếu chỉ có 1 disk, đổi thành `redundancy: EXTERNAL` và `disks: [CRS1]`.
- Response file có mật khẩu được ghi với quyền `0600` và xoá sau khi dùng xong.
- Nếu `scan_in_etc_hosts: true`, cluvfy và bước config tools sẽ cảnh báo về SCAN. Playbook bỏ qua cảnh báo này và tự kiểm tra Clusterware bằng `crsctl check cluster -all`.
- Kernel cmdline được thêm `transparent_hugepage=never`, có hiệu lực sau lần reboot tiếp theo.
