module O
  def self.included(base)
    klass = base
    klass.class_eval { o_helper }
  end

  def self.o_helper; end

  def self.own
    o_helper
  end
end

module G
  def self.included(base)
    setup(base)
  end

  def self.setup(base)
    base.class_eval { g_helper }
  end

  def self.g_helper; end
end

class OHost
  def self.o_helper; end
  def self.g_helper; end
  include O
  include G
end
