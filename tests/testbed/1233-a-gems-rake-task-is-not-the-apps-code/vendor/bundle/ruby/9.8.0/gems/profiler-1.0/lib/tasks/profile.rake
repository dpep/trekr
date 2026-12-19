namespace :profile do
  task :run do
    class User
      extend Profiler::Initializer
      param :name
    end
  end
end
