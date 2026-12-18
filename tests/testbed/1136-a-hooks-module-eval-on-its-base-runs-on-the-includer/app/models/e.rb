module E
  def self.included(klass)
    klass.module_eval { e_helper }
    klass.module_exec { e_other }
  end
end

class EHost
  def self.e_helper; end
  def self.e_other; end
  include E
end
