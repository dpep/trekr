module Jobs
  class Purge; end
end

module Orphans
  class Lost; end
end

class Runner
  def self.run(n) = "#{n}Purge".constantize
end
