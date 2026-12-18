module Helpy
  def self.mod_only; end

  def self.sx
    mod_only
  end
end

class Host
  def self.mod_only; end
  include Helpy
end
